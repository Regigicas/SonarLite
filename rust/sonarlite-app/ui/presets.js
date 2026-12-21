// "Presets" tab: edits the selected preset of one channel and manages the channel's presets
// (PresetEditorViewModel.cs). Like GG, every change goes straight to Sonar (which applies and
// saves it), built-in presets included; "Restablecer" brings back a preset's original values.

import { LatestValueSender, askName, clamp, confirmDialog, el, fmt, invoke, parseNumber, setOptions } from "./util.js";
import {
  BAND_TYPES, EqCurve, MAX_FREQUENCY, MAX_GAIN, MAX_Q, MIN_FREQUENCY, MIN_Q, frequencyText, gainText, qText, readBand,
  roundFrequency, roundGain, roundQ, usesGain,
} from "./eq.js";

const MAX_FAVORITES = 9;
const MAX_NAME_LENGTH = 40;
const LOCAL_CHANGE_GRACE = 1500;
const BOOSTS = ["bassBoostState", "voiceClarityState", "trebleBoostState"];

const $ = (id) => document.getElementById(id);

export class PresetEditor {
  constructor({ reportError, setStatus, refreshAll, isConnected }) {
    this.reportError = reportError;
    this.setStatus = setStatus;
    this.refreshAll = refreshAll;
    this.isConnected = isConnected;
    this.channels = [];
    this.channel = null;
    this.selected = {};
    this.config = null;
    this.settings = [];
    this.lastLocal = 0;
    this.loading = false;
    this.sender = new LatestValueSender((json) => invoke("update_config", { config: JSON.parse(json) }), reportError);

    this.eqBox = $("pe-eq");
    this.eqBox.addEventListener("change", () => {
      if (this.loading || !this.config) return;
      this.set("parametricEQ.enabled", this.eqBox.checked);
      // GG keeps the bass / voice / treble boosts switched on and off together with the EQ.
      if (!this.isVoice) for (const boost of BOOSTS) this.set(`${boost}.enabled`, this.eqBox.checked);
      this.commit();
    });
    this.curve = new EqCurve($("eq-curve"), {
      bands: () => this.bands(),
      enabled: () => !!this.config && this.get("parametricEQ.enabled") === true,
      onMove: (n, frequency, gain) => this.moveBand(n, frequency, gain),
      onQ: (n, q) => this.setBandField(n, "qFactor", roundQ(q)),
    });
    this.buildBandRows();

    $("pe-channel").addEventListener("change", () => {
      this.channel = this.channels.find((c) => c.vad === $("pe-channel").value) ?? this.channels[0];
      this.buildSections();
      this.load(this.selected[this.channel.vad]);
    });
    $("pe-preset").addEventListener("change", async () => {
      try {
        await invoke("select_preset", { id: $("pe-preset").value });
      } catch (e) {
        this.reportError(e);
      }
      await this.refreshAll();
    });
    $("pe-favorite").addEventListener("click", () => this.toggleFavorite());
    $("pe-new").addEventListener("click", () => this.create(false));
    $("pe-duplicate").addEventListener("click", () => this.create(true));
    $("pe-rename").addEventListener("click", () => this.rename());
    $("pe-reset").addEventListener("click", () => this.reset());
    $("pe-delete").addEventListener("click", () => this.remove());
  }

  setChannels(channels) {
    this.channels = channels;
    this.channel = channels[0];
    setOptions($("pe-channel"), channels, this.channel.vad, (c) => c.name, (c) => c.vad);
    this.buildSections();
  }

  get isVoice() {
    return this.channel?.vad === "chatRender" || this.channel?.vad === "chatCapture";
  }

  // --- Config access -----------------------------------------------------------------

  get(path) {
    let node = this.config?.data;
    for (const part of path.split(".")) node = node && typeof node === "object" ? node[part] : undefined;
    return node;
  }

  set(path, value) {
    if (!this.config) return;
    const parts = path.split(".");
    let node = this.config.data;
    for (const part of parts.slice(0, -1)) {
      if (!node[part] || typeof node[part] !== "object") node[part] = {};
      node = node[part];
    }
    node[parts.at(-1)] = value;
  }

  /** Sends the edited preset (only the latest state while values keep changing). */
  commit() {
    if (!this.config || !this.isConnected()) return;
    this.lastLocal = Date.now();
    this.refreshEnabled();
    this.curve.draw();
    this.sender.post(JSON.stringify(this.config));
  }

  /** Latest selected configs from Sonar; reloads the editor unless the user is mid-edit. */
  applySelected(selected) {
    this.selected = selected ?? {};
    if (!this.channel) return;
    const server = this.selected[this.channel.vad];
    const editing = this.sender.busy || Date.now() - this.lastLocal < LOCAL_CHANGE_GRACE;
    if (!server || server.id !== this.config?.id || !editing) this.load(server);
    else this.refreshToolbar();
  }

  clear() {
    this.selected = {};
    this.load(null);
  }

  load(config) {
    this.config = config ? structuredClone(config) : null;
    if (this.config && (typeof this.config.data !== "object" || this.config.data === null)) this.config.data = {};
    this.loading = true;
    try {
      if (this.config) {
        this.eqBox.checked = this.get("parametricEQ.enabled") === true;
        for (const setting of this.settings) setting.load();
        for (const row of this.bandRows) row.load();
      }
    } finally {
      this.loading = false;
    }
    $("pe-body").hidden = !this.config;
    $("pe-info").textContent = !this.config
      ? ""
      : this.config.isPreset
        ? "Preset de SteelSeries: los cambios se guardan en él y «Restablecer» recupera sus valores originales. Para tener tu versión aparte, duplícalo."
        : "Preset propio: los cambios se aplican y se guardan al momento.";
    this.refreshEnabled();
    this.refreshToolbar();
    this.curve.draw();
  }

  draw() {
    this.curve.draw();
  }

  refreshEnabled() {
    for (const setting of this.settings) setting.refreshEnabled();
    for (const row of this.bandRows) row.refreshEnabled();
  }

  get presets() {
    return this.channel?.presets ?? [];
  }

  refreshToolbar() {
    if (!this.channel) return;
    if (document.activeElement !== $("pe-preset")) {
      setOptions($("pe-preset"), this.presets, this.channel.presetId, (p) => (p.isFavorite ? `★ ${p.name}` : p.name), (p) => p.id);
    }
    const c = this.config;
    const disable = (id, off) => {
      $(id).dataset.disabled = off ? "1" : "0";
      $(id).disabled = off || !this.isConnected();
    };
    disable("pe-favorite", !c);
    disable("pe-duplicate", !c);
    disable("pe-reset", !c);
    disable("pe-rename", !c || c.isPreset);
    // Sonar's built-in presets can't be deleted, and a channel keeps at least one of its own.
    disable("pe-delete", !c || c.isPreset || this.presets.filter((p) => !p.isPreset).length <= 1);
    $("pe-favorite").setAttribute("aria-pressed", String(!!c?.isFavorite));
  }

  // --- Preset management -------------------------------------------------------------

  async toggleFavorite() {
    const c = this.config;
    if (!c) return;
    const favorite = !c.isFavorite;
    if (favorite && this.presets.filter((p) => p.isFavorite).length >= MAX_FAVORITES) {
      this.setStatus(`${this.channel.name} ya tiene ${MAX_FAVORITES} favoritos, el máximo de Sonar`);
      return;
    }
    await this.manage(() => invoke("set_config_favorite", { id: c.id, vad: this.channel.vad, favorite }));
  }

  async create(duplicate) {
    const source = this.config;
    if (duplicate && !source) return;
    const name = await this.askName(duplicate ? "Duplicar preset" : "Nuevo preset",
      this.uniqueName(duplicate ? `${source.name} *` : "Nuevo preset"), null);
    if (name === null) return;
    const config = {
      name,
      virtualAudioDevice: this.channel.vad,
      isPreset: false,
      // -1: Sonar fills in its current schema version.
      schemaVersion: duplicate ? source.schemaVersion ?? null : -1,
    };
    if (duplicate) {
      // As GG: copy the settings, but a copy of a built-in preset gets the channel's default
      // icon. Its reset values are Sonar's neutral ones, not the source's.
      config.data = structuredClone(source.data);
      if (!source.isPreset && source.image !== undefined) config.image = structuredClone(source.image);
    }
    await this.manage(() => invoke("create_config", { config }));
  }

  async rename() {
    const c = this.config;
    if (!c || c.isPreset) return;
    const name = await this.askName("Renombrar preset", c.name, c.name);
    if (name === null || name === c.name) return;
    c.name = name;
    await this.manage(() => invoke("rename_config", { config: c }));
  }

  async reset() {
    const c = this.config;
    if (!c) return;
    if (!(await confirmDialog("Restablecer preset",
      `¿Restablecer «${c.name}»? Todos sus ajustes volverán a los valores predeterminados.`, "Restablecer"))) return;
    if (c.defaultData && typeof c.defaultData === "object") c.data = structuredClone(c.defaultData);
    const config = this.config;
    this.load(config);
    this.commit();
  }

  async remove() {
    const c = this.config;
    if (!c || c.isPreset || this.presets.filter((p) => !p.isPreset).length <= 1) return;
    if (!(await confirmDialog("Borrar preset", `¿Borrar el preset «${c.name}»? No se puede deshacer.`, "Borrar"))) return;
    await this.manage(() => invoke("delete_config", { id: c.id, vad: this.channel.vad, isPreset: !!c.isPreset }));
  }

  /** Runs a change to the preset list, then reloads the list and the selection. */
  async manage(action) {
    try {
      await action();
    } catch (e) {
      this.reportError(e);
    }
    await this.refreshAll();
  }

  /** GG adds " *" until the name is free. */
  uniqueName(name) {
    while (this.isNameTaken(name, null) && name.length < MAX_NAME_LENGTH - 1) name += " *";
    return name;
  }

  isNameTaken(name, current) {
    if (current !== null && name.toLowerCase() === current.toLowerCase()) return false;
    return this.presets.some((p) => p.name.toLowerCase() === name.toLowerCase());
  }

  askName(title, initial, current) {
    return askName(title, initial, (name) =>
      name.length === 0 ? "Escribe un nombre"
        : name.length > MAX_NAME_LENGTH ? `Máximo ${MAX_NAME_LENGTH} caracteres`
          : this.isNameTaken(name, current) ? `Ya hay un preset de ${this.channel.name} con ese nombre`
            : null);
  }

  // --- Settings per kind of channel (ranges and rules taken from GG's UI) ----------------

  buildSections() {
    this.settings = [];
    const container = $("pe-sections");
    container.replaceChildren();
    const sections = this.isVoice ? this.voiceSections() : this.playbackSections();
    for (const section of sections) {
      const card = el("div", { class: "card section" });
      if (section.toggle) card.append(section.toggle.node);
      else card.append(el("span", { class: "title" }, section.title));
      for (const item of section.items) card.append(item.node);
      if (section.note) card.append(el("p", { class: "note" }, section.note));
      container.append(card);
    }
  }

  toggle(label, path, { enabledWhen, title } = {}) {
    const box = el("input", { type: "checkbox" });
    const node = el("label", { class: title ? "title" : "toggle-row" }, box, label);
    const setting = {
      node,
      get value() { return box.checked; },
      load: () => { box.checked = this.get(path) === true; },
      refreshEnabled: () => {
        const on = enabledWhen ? enabledWhen() : true;
        box.disabled = !on;
        node.classList.toggle("disabled", !on);
      },
    };
    box.addEventListener("change", () => {
      if (this.loading) return;
      this.set(path, box.checked);
      this.commit();
    });
    this.settings.push(setting);
    return setting;
  }

  /** A slider in display units; `toSlider` / `fromSlider` convert from and to Sonar's value. */
  slider(label, path, min, max, step, format, { toSlider, fromSlider, enabledWhen, onChanged } = {}) {
    const input = el("input", { type: "range", min: String(min), max: String(max), step: String(step) });
    const value = el("span", { class: "value" });
    const node = el("div", { class: "row" }, el("span", {}, label), input, value);
    const show = (v) => { value.textContent = format(Math.abs(v) < step / 2 ? 0 : v); };
    const setting = {
      node,
      load: () => {
        const stored = typeof this.get(path) === "number" ? this.get(path) : 0;
        const v = clamp(toSlider ? toSlider(stored) : stored, min, max);
        input.value = String(v);
        show(v);
      },
      refreshEnabled: () => {
        const on = enabledWhen ? enabledWhen() : true;
        input.disabled = !on;
        node.classList.toggle("disabled", !on);
      },
    };
    input.addEventListener("input", () => {
      const v = clamp(Math.round(Number(input.value) / step) * step, min, max) || 0;
      show(v);
      if (this.loading) return;
      const stored = Math.round((fromSlider ? fromSlider(v) : v) * 10000) / 10000;
      this.set(path, stored);
      onChanged?.(stored);
      this.commit();
    });
    this.settings.push(setting);
    return setting;
  }

  choice(label, path, options, enabledWhen) {
    const select = el("select", {}, options.map((o) => el("option", { value: o.value }, o.label)));
    const node = el("div", { class: "row choice" }, el("span", {}, label), select);
    const setting = {
      node,
      load: () => {
        const current = this.get(path);
        select.value = typeof current === "string" ? current : "";
        if (!options.some((o) => o.value === current)) select.selectedIndex = -1;
      },
      refreshEnabled: () => {
        const on = enabledWhen ? enabledWhen() : true;
        select.disabled = !on;
        node.classList.toggle("disabled", !on);
      },
    };
    select.addEventListener("change", () => {
      if (this.loading) return;
      this.set(path, select.value);
      this.commit();
    });
    this.settings.push(setting);
    return setting;
  }

  /** A 0..1 value shown as 0..100 %. */
  percent(label, path, enabledWhen) {
    return this.slider(label, path, 0, 100, 1, (v) => `${fmt(v)} %`, {
      toSlider: (v) => v * 100, fromSlider: (p) => p / 100, enabledWhen,
    });
  }

  /** Game, media and aux. */
  playbackSections() {
    const eqOn = () => this.eqBox.checked;
    const db = (v) => `${fmt(v, 1)} dB`;
    const boost = (label, state) => this.slider(label, `${state}.value`, -12, 12, 0.1, db, {
      enabledWhen: eqOn, onChanged: () => this.set(`${state}.enabled`, eqOn()),
    });
    const surround = this.toggle("Audio espacial", "virtualSurroundState", { title: true });
    const smartVolume = this.toggle("Smart Volume", "smartVolume.enabled", { title: true });
    return [
      {
        title: "Graves, voz y agudos",
        items: [boost("Graves", "bassBoostState"), boost("Voz", "voiceClarityState"), boost("Agudos", "trebleBoostState")],
        note: "Refuerzos aparte de las bandas; se activan y desactivan con el ecualizador.",
      },
      {
        toggle: surround,
        items: [this.choice("Modo", "formFactor",
          [{ value: "headphones", label: "Auriculares" }, { value: "speakers", label: "Altavoces" }], () => surround.value)],
      },
      { title: "Aumento de volumen", items: [this.slider("Ganancia", "generalGain", 0, 12, 0.1, db)] },
      {
        toggle: smartVolume,
        items: [this.percent("Nivel", "smartVolume.volumeLevel", () => smartVolume.value)],
        note: "Iguala el volumen entre sonidos fuertes y suaves.",
      },
    ];
  }

  /** Chat (incoming voice) and microphone. */
  voiceSections() {
    const clearCast = this.toggle("Cancelación de ruido IA (ClearCast)", "noiseCancelingState.enabled", { title: true });
    const background = this.toggle("Ruido de fondo", "noiseReductionState.enabled", { enabledWhen: () => !clearCast.value });
    const impact = this.toggle("Ruido de impactos", "impactNoiseReductionState.enabled", { enabledWhen: () => !clearCast.value });
    const gate = this.toggle("Puerta de ruido", "noiseGateState.enabled", { title: true });
    const autoGate = this.toggle("Umbral automático", "automaticNoiseGateState.enabled", { enabledWhen: () => gate.value });
    const stabilizer = this.toggle("Estabilizador de volumen", "volumeStabilizerState.enabled", { title: true });
    const isMic = this.channel.vad === "chatCapture";
    return [
      {
        toggle: clearCast,
        items: [this.slider("Intensidad", "noiseCancelingState.value", 0, 100, 1, (v) => `${fmt(v)} %`, {
          toSlider: noiseCancelingToPercent, fromSlider: percentToNoiseCanceling, enabledWhen: () => clearCast.value,
        })],
        note: isMic ? "Elimina el ruido de tu micrófono." : "Elimina el ruido de las voces que te llegan.",
      },
      {
        title: "Reducción de ruido",
        items: [
          background, this.percent("Intensidad", "noiseReductionState.value", () => !clearCast.value && background.value),
          impact, this.percent("Intensidad", "impactNoiseReductionState.value", () => !clearCast.value && impact.value),
        ],
        note: "No se usa con la cancelación de ruido IA activada.",
      },
      {
        toggle: gate,
        items: [autoGate, this.slider("Umbral", "noiseGateState.value", -60, -10, 0.1, (v) => `${fmt(v, 1)} dB`, {
          enabledWhen: () => gate.value && !autoGate.value,
        })],
      },
      { toggle: stabilizer, items: [this.percent("Nivel", "volumeStabilizerState.value", () => stabilizer.value)] },
    ];
  }

  // --- Parametric EQ bands -----------------------------------------------------------

  bands() {
    if (!this.config) return [];
    return Array.from({ length: 10 }, (_, i) => readBand((p) => this.get(p), i + 1));
  }

  setBandField(n, field, value) {
    if (!this.config || this.loading) return;
    this.set(`parametricEQ.filter${n}.${field}`, value);
    this.bandRows[n - 1].load();
    this.commit();
  }

  /** Moves a band's point on the curve: frequency and gain in one update. */
  moveBand(n, frequency, gain) {
    const band = readBand((p) => this.get(p), n);
    const f = roundFrequency(frequency);
    const g = usesGain(band.type) ? roundGain(gain) : band.gain;
    if (f === band.frequency && g === band.gain) return;
    this.set(`parametricEQ.filter${n}.frequency`, f);
    this.set(`parametricEQ.filter${n}.gain`, g);
    this.bandRows[n - 1].load();
    this.commit();
  }

  buildBandRows() {
    const container = $("eq-bands");
    this.bandRows = [];
    for (let n = 1; n <= 10; n++) {
      const on = el("input", { type: "checkbox" });
      const type = el("select", {}, BAND_TYPES.map((t) => el("option", { value: t.value }, t.label)));
      const freq = logSlider(MIN_FREQUENCY, MAX_FREQUENCY, 0.005, "freq");
      const freqText = el("input", { class: "freq-text" });
      const gain = el("input", { type: "range", min: String(-MAX_GAIN), max: String(MAX_GAIN), step: "0.1", class: "gain-slider" });
      const gainBox = el("input", { class: "gain-text" });
      const q = logSlider(MIN_Q, MAX_Q, 0.01, "q");
      const qBox = el("input", { class: "q-text" });
      const node = el("div", { class: "band" },
        el("label", { title: "Activa o desactiva la banda" }, on, String(n)), type, freq, freqText, gain, gainBox, q, qBox);
      container.append(node);

      const read = () => readBand((p) => this.get(p), n);
      const row = {
        load: () => {
          const b = read();
          on.checked = b.on;
          type.value = b.type;
          if (!BAND_TYPES.some((t) => t.value === b.type)) type.selectedIndex = -1;
          freq.value = String(Math.log10(b.frequency));
          if (document.activeElement !== freqText) freqText.value = frequencyText(b.frequency);
          gain.value = String(b.gain);
          if (document.activeElement !== gainBox) gainBox.value = gainText(b.gain);
          q.value = String(Math.log10(b.q));
          if (document.activeElement !== qBox) qBox.value = qText(b.q);
          row.refreshEnabled();
        },
        refreshEnabled: () => {
          const b = read();
          const eqOn = this.eqBox.checked;
          const editable = eqOn && b.on;
          const gainEditable = editable && usesGain(b.type);
          on.disabled = !eqOn;
          node.classList.toggle("disabled", !eqOn);
          for (const input of [type, freq, freqText, q, qBox]) {
            input.disabled = !editable;
            input.classList.toggle("dim", eqOn && !editable);
          }
          for (const input of [gain, gainBox]) {
            input.disabled = !gainEditable;
            input.classList.toggle("dim", eqOn && !gainEditable);
          }
        },
      };
      this.bandRows.push(row);

      on.addEventListener("change", () => this.setBandField(n, "enabled", on.checked));
      type.addEventListener("change", () => this.setBandField(n, "type", type.value));
      freq.addEventListener("input", () => this.setBandField(n, "frequency", roundFrequency(10 ** Number(freq.value))));
      gain.addEventListener("input", () => this.setBandField(n, "gain", roundGain(Number(gain.value))));
      q.addEventListener("input", () => this.setBandField(n, "qFactor", roundQ(10 ** Number(q.value))));
      textBox(freqText, (v) => this.setBandField(n, "frequency", roundFrequency(v)), () => row.load());
      textBox(gainBox, (v) => this.setBandField(n, "gain", roundGain(v)), () => row.load());
      textBox(qBox, (v) => this.setBandField(n, "qFactor", roundQ(v)), () => row.load());
    }
  }
}

/** A range input over log10 of the value. */
function logSlider(min, max, step, cls) {
  return el("input", { type: "range", min: String(Math.log10(min)), max: String(Math.log10(max)), step: String(step), class: cls });
}

/** Applies a typed value on Enter or on losing focus; reverts the text when it isn't a number. */
function textBox(input, apply, revert) {
  const commit = () => {
    const v = parseNumber(input.value);
    if (!Number.isNaN(v)) apply(v);
    input.blur();
    revert();
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      commit();
      input.focus();
      input.select();
    }
  });
  input.addEventListener("change", commit);
}

// GG shows ClearCast's strength on a log scale: value v ∈ [0, 1] maps to a gain from -60 to 0 dB.
function noiseCancelingToPercent(v) {
  return 100 * clamp(10 ** ((60 * v - 60) / 20), 0, 1);
}

function percentToNoiseCanceling(percent) {
  return percent <= 0 ? 0 : clamp(1 + Math.log10(percent / 100) / 3, 0, 1);
}
