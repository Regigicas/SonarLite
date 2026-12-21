// The parametric EQ's bands and curve (EqBand.cs and EqCurve.cs of the WPF app).

import { clamp, fmt, fmtTrim } from "./util.js";

export const MIN_FREQUENCY = 20;
export const MAX_FREQUENCY = 20000;
export const MAX_GAIN = 12;
export const MIN_Q = 0.5;
export const MAX_Q = 10;

/** The types GG's UI offers (Sonar knows a few more, which are shown blank). */
export const BAND_TYPES = [
  { value: "peakingEQ", label: "Campana" },
  { value: "lowShelving", label: "Estante graves" },
  { value: "highShelving", label: "Estante agudos" },
  { value: "lowPass", label: "Paso bajo" },
  { value: "highPass", label: "Paso alto" },
  { value: "notchFilter", label: "Rechazo (notch)" },
];

/** Pass and notch filters have no gain. */
export const usesGain = (type) => type === "peakingEQ" || type === "lowShelving" || type === "highShelving";

export const roundFrequency = (f) => {
  const v = clamp(f, MIN_FREQUENCY, MAX_FREQUENCY);
  return v < 1000 ? Math.round(v * 10) / 10 : Math.round(v);
};
export const roundGain = (g) => Math.round(clamp(g, -MAX_GAIN, MAX_GAIN) * 10) / 10 || 0;
export const roundQ = (q) => {
  const v = clamp(q, MIN_Q, MAX_Q);
  const digits = q < 1 ? 1000 : 100;
  return Math.round(v * digits) / digits;
};

export const frequencyText = (f) => (f < 1000 ? fmtTrim(f, 0, 1) : fmt(f));
export const gainText = (g) => fmt(Math.abs(g) < 0.05 ? 0 : g, 1);
export const qText = (q) => fmtTrim(q, 1, 3);

/** A band's values as the editor shows them, clamped like EqBand.Load. */
export function readBand(get, n) {
  const path = `parametricEQ.filter${n}.`;
  return {
    number: n,
    on: get(path + "enabled") === true,
    type: typeof get(path + "type") === "string" ? get(path + "type") : "peakingEQ",
    frequency: clamp(num(get(path + "frequency"), 1000), MIN_FREQUENCY, MAX_FREQUENCY),
    gain: clamp(num(get(path + "gain"), 0), -MAX_GAIN, MAX_GAIN),
    q: clamp(num(get(path + "qFactor"), 0.7071), MIN_Q, MAX_Q),
  };
}

const num = (v, fallback) => (typeof v === "number" ? v : fallback);

// --- Curve -------------------------------------------------------------------------------

const SAMPLE_RATE = 48000;
const RANGE_DB = 15;
const SAMPLES = 240;
const POINT_RADIUS = 8;
const LEFT_MARGIN = 30;
const BOTTOM_MARGIN = 18;
const GRID_FREQUENCIES = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];
const GRID_DB = [12, 6, 0, -6, -12];

/**
 * Draws the sum of the active bands, as RBJ-cookbook biquads at 48 kHz, and lets the user
 * drag each band's point: left/right for frequency, up/down for gain, wheel for Q.
 * Bass/voice/treble boosts are separate APO effects and aren't drawn.
 */
export class EqCurve {
  /** `bands()` returns the bands; `onMove(n, frequency, gain)` and `onQ(n, q)` apply changes. */
  constructor(canvas, { bands, onMove, onQ, enabled }) {
    this.canvas = canvas;
    this.bands = bands;
    this.onMove = onMove;
    this.onQ = onQ;
    this.enabled = enabled;
    this.hover = null;
    this.drag = null;
    canvas.addEventListener("pointerdown", (e) => this.pointerDown(e));
    canvas.addEventListener("pointermove", (e) => this.pointerMove(e));
    canvas.addEventListener("pointerup", (e) => this.pointerUp(e));
    canvas.addEventListener("pointerleave", () => {
      if (this.drag === null) this.setHover(null);
    });
    canvas.addEventListener("wheel", (e) => this.wheel(e), { passive: false });
    new ResizeObserver(() => this.draw()).observe(canvas);
  }

  get plot() {
    const w = this.canvas.clientWidth;
    const h = this.canvas.clientHeight;
    return {
      left: LEFT_MARGIN,
      top: POINT_RADIUS,
      width: Math.max(1, w - LEFT_MARGIN - POINT_RADIUS),
      height: Math.max(1, h - BOTTOM_MARGIN - POINT_RADIUS),
    };
  }

  xOf(f) {
    const p = this.plot;
    return p.left + (Math.log(f / MIN_FREQUENCY) / Math.log(MAX_FREQUENCY / MIN_FREQUENCY)) * p.width;
  }

  yOf(db) {
    const p = this.plot;
    return p.top + ((RANGE_DB - clamp(db, -RANGE_DB - 1, RANGE_DB + 1)) / (2 * RANGE_DB)) * p.height;
  }

  frequencyAt(x) {
    const p = this.plot;
    return MIN_FREQUENCY * Math.pow(MAX_FREQUENCY / MIN_FREQUENCY, (x - p.left) / p.width);
  }

  dbAt(y) {
    const p = this.plot;
    return RANGE_DB - ((y - p.top) / p.height) * 2 * RANGE_DB;
  }

  pointOf(b) {
    return { x: this.xOf(b.frequency), y: this.yOf(usesGain(b.type) ? b.gain : 0) };
  }

  draw() {
    const canvas = this.canvas;
    const ratio = window.devicePixelRatio || 1;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    if (!w || !h) return;
    canvas.width = Math.round(w * ratio);
    canvas.height = Math.round(h * ratio);
    const ctx = canvas.getContext("2d");
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const style = getComputedStyle(document.documentElement);
    const accent = style.getPropertyValue("--accent").trim();
    const grid = style.getPropertyValue("--divider").trim();
    const text = style.getPropertyValue("--text-2").trim();
    const pointFill = style.getPropertyValue("--point-fill").trim();
    const p = this.plot;
    canvas.style.opacity = this.enabled() ? "1" : "0.4";

    ctx.font = "10px 'Segoe UI', sans-serif";
    ctx.fillStyle = text;
    ctx.strokeStyle = grid;
    ctx.lineWidth = 1;
    ctx.textBaseline = "top";
    for (const f of GRID_FREQUENCIES) {
      const x = Math.round(this.xOf(f)) + 0.5;
      line(ctx, x, p.top, x, p.top + p.height);
      const label = f >= 1000 ? `${f / 1000}k` : `${f}`;
      const width = ctx.measureText(label).width;
      ctx.fillText(label, clamp(x - width / 2, p.left, p.left + p.width - width), p.top + p.height + 3);
    }
    ctx.textBaseline = "middle";
    for (const db of GRID_DB) {
      const y = Math.round(this.yOf(db)) + 0.5;
      ctx.lineWidth = db === 0 ? 1.5 : 1;
      line(ctx, p.left, y, p.left + p.width, y);
      const label = db > 0 ? `+${db}` : `${db}`;
      ctx.fillText(label, p.left - ctx.measureText(label).width - 6, y);
    }

    const bands = this.bands().filter((b) => b.on);
    const filters = bands.map(biquad);
    const points = [];
    for (let i = 0; i <= SAMPLES; i++) {
      const x = p.left + (p.width * i) / SAMPLES;
      const omega = (2 * Math.PI * this.frequencyAt(x)) / SAMPLE_RATE;
      let db = 0;
      for (const filter of filters) db += magnitudeDb(filter, omega);
      points.push([x, this.yOf(db)]);
    }
    ctx.save();
    ctx.beginPath();
    ctx.rect(p.left, p.top, p.width, p.height);
    ctx.clip();
    const zero = this.yOf(0);
    ctx.beginPath();
    ctx.moveTo(p.left, zero);
    for (const [x, y] of points) ctx.lineTo(x, y);
    ctx.lineTo(p.left + p.width, zero);
    ctx.closePath();
    ctx.globalAlpha = 0.18;
    ctx.fillStyle = accent;
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.beginPath();
    points.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
    ctx.strokeStyle = accent;
    ctx.lineWidth = 2;
    ctx.lineJoin = "round";
    ctx.stroke();
    ctx.restore();

    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    for (const band of bands) {
      const active = band.number === this.drag || band.number === this.hover;
      const c = this.pointOf(band);
      ctx.beginPath();
      ctx.arc(c.x, c.y, POINT_RADIUS, 0, 2 * Math.PI);
      ctx.fillStyle = active ? accent : pointFill;
      ctx.fill();
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = accent;
      ctx.stroke();
      ctx.fillStyle = active ? pointFill : text;
      ctx.fillText(String(band.number), c.x, c.y + 0.5);
    }

    // Readout of the band under the mouse.
    const shown = bands.find((b) => b.number === (this.drag ?? this.hover));
    if (shown) {
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      ctx.font = "11px 'Segoe UI', sans-serif";
      ctx.fillStyle = text;
      const readout = usesGain(shown.type)
        ? `Banda ${shown.number} · ${frequencyText(shown.frequency)} Hz · ${gainText(shown.gain)} dB · Q ${qText(shown.q)}`
        : `Banda ${shown.number} · ${frequencyText(shown.frequency)} Hz · Q ${qText(shown.q)}`;
      ctx.fillText(readout, p.left + 6, p.top + 2);
    }
  }

  bandAt(x, y) {
    let best = null;
    let bestDistance = POINT_RADIUS + 4;
    for (const band of this.bands()) {
      if (!band.on) continue;
      const c = this.pointOf(band);
      const distance = Math.hypot(c.x - x, c.y - y);
      if (distance <= bestDistance) {
        best = band.number;
        bestDistance = distance;
      }
    }
    return best;
  }

  setHover(n) {
    if (n === this.hover) return;
    this.hover = n;
    this.canvas.style.cursor = n === null ? "" : "move";
    this.draw();
  }

  pointerDown(e) {
    if (!this.enabled() || e.button !== 0) return;
    this.drag = this.bandAt(e.offsetX, e.offsetY);
    if (this.drag !== null) {
      this.canvas.setPointerCapture(e.pointerId);
      e.preventDefault();
    }
  }

  pointerMove(e) {
    if (!this.enabled()) return;
    if (this.drag === null) {
      this.setHover(this.bandAt(e.offsetX, e.offsetY));
      return;
    }
    const p = this.plot;
    const x = clamp(e.offsetX, p.left, p.left + p.width);
    const y = clamp(e.offsetY, p.top, p.top + p.height);
    this.onMove(this.drag, this.frequencyAt(x), this.dbAt(y));
  }

  pointerUp(e) {
    if (this.drag === null) return;
    this.canvas.releasePointerCapture(e.pointerId);
    this.drag = null;
    this.draw();
  }

  wheel(e) {
    const n = this.drag ?? this.hover;
    if (n === null || !this.enabled()) return;
    const band = this.bands().find((b) => b.number === n);
    this.onQ(n, band.q * Math.pow(1.1, -e.deltaY / 100));
    e.preventDefault();
  }
}

function line(ctx, x1, y1, x2, y2) {
  ctx.beginPath();
  ctx.moveTo(x1, y1);
  ctx.lineTo(x2, y2);
  ctx.stroke();
}

/** One band as a biquad (Robert Bristow-Johnson's Audio EQ Cookbook). */
function biquad(band) {
  const w0 = (2 * Math.PI * band.frequency) / SAMPLE_RATE;
  const cos = Math.cos(w0);
  const alpha = Math.sin(w0) / (2 * band.q);
  const a = Math.pow(10, band.gain / 40);
  const s = 2 * Math.sqrt(a) * alpha;
  let c;
  switch (band.type) {
    case "lowPass": c = [(1 - cos) / 2, 1 - cos, (1 - cos) / 2, 1 + alpha, -2 * cos, 1 - alpha]; break;
    case "highPass": c = [(1 + cos) / 2, -(1 + cos), (1 + cos) / 2, 1 + alpha, -2 * cos, 1 - alpha]; break;
    case "notchFilter": c = [1, -2 * cos, 1, 1 + alpha, -2 * cos, 1 - alpha]; break;
    case "lowShelving":
      c = [a * ((a + 1) - (a - 1) * cos + s), 2 * a * ((a - 1) - (a + 1) * cos), a * ((a + 1) - (a - 1) * cos - s),
        (a + 1) + (a - 1) * cos + s, -2 * ((a - 1) + (a + 1) * cos), (a + 1) + (a - 1) * cos - s];
      break;
    case "highShelving":
      c = [a * ((a + 1) + (a - 1) * cos + s), -2 * a * ((a - 1) + (a + 1) * cos), a * ((a + 1) + (a - 1) * cos - s),
        (a + 1) - (a - 1) * cos + s, 2 * ((a - 1) - (a + 1) * cos), (a + 1) - (a - 1) * cos - s];
      break;
    case "peakingEQ": c = [1 + alpha * a, -2 * cos, 1 - alpha * a, 1 + alpha / a, -2 * cos, 1 - alpha / a]; break;
    // Types GG doesn't offer: drawn flat.
    default: c = [1, 0, 0, 1, 0, 0];
  }
  const [b0, b1, b2, a0, a1, a2] = c;
  return { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 };
}

/** |H(e^jw)| in dB. */
function magnitudeDb(f, w) {
  const cos1 = Math.cos(w), sin1 = Math.sin(w), cos2 = Math.cos(2 * w), sin2 = Math.sin(2 * w);
  const numRe = f.b0 + f.b1 * cos1 + f.b2 * cos2, numIm = f.b1 * sin1 + f.b2 * sin2;
  const denRe = 1 + f.a1 * cos1 + f.a2 * cos2, denIm = f.a1 * sin1 + f.a2 * sin2;
  const num = numRe * numRe + numIm * numIm, den = denRe * denRe + denIm * denIm;
  return 10 * Math.log10(Math.max(num, 1e-12) / Math.max(den, 1e-12));
}
