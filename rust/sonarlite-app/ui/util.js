// Shared helpers for the page.

export const { invoke } = window.__TAURI__.core;
export const { listen } = window.__TAURI__.event;

/**
 * Sends only the latest value of a fast-changing input (e.g. a slider being dragged),
 * never more than one request in flight.
 */
export class LatestValueSender {
  constructor(send, onError) {
    this.send = send;
    this.onError = onError;
    this.latest = undefined;
    this.running = false;
  }

  /** A value is being sent or waiting to be. */
  get busy() { return this.running; }

  post(value) {
    this.latest = value;
    if (!this.running) this.run();
  }

  async run() {
    this.running = true;
    try {
      let sent;
      do {
        sent = this.latest;
        await this.send(sent);
        await new Promise((r) => setTimeout(r, 30));
      } while (sent !== this.latest);
    } catch (e) {
      this.onError(e);
    } finally {
      this.running = false;
    }
  }
}

/** Creates an element: el("div", { class: "x", onclick }, child, "text"). */
export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key === "class") node.className = value;
    else if (key in node && typeof value !== "string") node[key] = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

/** Number with Spanish decimals: fmt(-3.25, 1) → "-3,3". Never shows "-0,0". */
export function fmt(value, decimals = 0) {
  let text = value.toFixed(decimals);
  if (/^-0(\.0*)?$/.test(text)) text = text.slice(1);
  return text.replace(".", ",");
}

/** Like .NET's "0.#" / "0.0##": up to `max` decimals, at least `min`. */
export function fmtTrim(value, min, max) {
  let text = value.toFixed(max);
  if (max > min) text = text.replace(new RegExp(`0{1,${max - min}}$`), "");
  if (text.endsWith(".")) text = text.slice(0, -1);
  if (/^-0(\.0*)?$/.test(text)) text = text.slice(1);
  return text.replace(".", ",");
}

/** Accepts both "0,7" and "0.7" (and stray units). NaN when there is no number. */
export function parseNumber(text) {
  const cleaned = [...text].filter((c) => /[\d.,+-]/.test(c)).join("").replace(",", ".");
  return cleaned ? Number.parseFloat(cleaned) : Number.NaN;
}

export const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));

export const sameList = (a, b, key) => a.length === b.length && a.every((x, i) => key(x) === key(b[i]));

/** Replaces a <select>'s options unless the same ones are there already. */
export function setOptions(select, items, value, label, keyOf = (x) => x.value) {
  const current = [...select.options].map((o) => `${o.value}\u0000${o.textContent}`);
  const wanted = items.map((x) => `${keyOf(x)}\u0000${label(x)}`);
  if (current.length !== wanted.length || current.some((c, i) => c !== wanted[i])) {
    select.replaceChildren(...items.map((x) => el("option", { value: keyOf(x) }, label(x))));
  }
  select.value = value ?? "";
  if (value === null || value === undefined || select.value !== String(value)) select.selectedIndex = -1;
}

// --- Dialogs ---------------------------------------------------------------------------

const dialog = document.getElementById("dialog");

function openDialog({ title, message, input, confirm, validate }) {
  const box = document.getElementById("dialog-input");
  const error = document.getElementById("dialog-error");
  const ok = document.getElementById("dialog-ok");
  document.getElementById("dialog-title").textContent = title;
  const text = document.getElementById("dialog-message");
  text.textContent = message ?? "";
  text.hidden = !message;
  box.hidden = input === undefined;
  error.hidden = input === undefined;
  ok.textContent = confirm ?? "Aceptar";
  box.value = input ?? "";
  const check = () => {
    const problem = validate ? validate(box.value.trim()) : null;
    error.textContent = problem ?? "";
    ok.disabled = !!problem;
  };
  box.oninput = check;
  check();
  return new Promise((resolve) => {
    dialog.onclose = () => resolve(dialog.returnValue === "ok" ? box.value.trim() : null);
    dialog.returnValue = "";
    dialog.showModal();
    if (input !== undefined) {
      box.focus();
      box.select();
    }
  });
}

/** Asks for a name; resolves to it, or null when cancelled. */
export function askName(title, initial, validate) {
  return openDialog({ title, input: initial, validate });
}

export async function confirmDialog(title, message, confirm) {
  return (await openDialog({ title, message, confirm })) !== null;
}
