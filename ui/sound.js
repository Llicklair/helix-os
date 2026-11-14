// ampliacion.md, S2: the volume, in the tray and in Ajustes › Sonido. It is the sound server's
// (helix-sound, D4), applied there to every sample, and kept for this person by the shell server
// (GET and POST /sound). «Probar sonido» plays a short sound the shell server makes.
import { icon } from "./icons.js";

let sound = null;          // the last GET /sound: {available, volume, muted}
let sending = null;
const panels = new Set();

export function soundState() { return sound && { ...sound }; }

function iconName(s) {
  if (!s?.available || s.muted || s.volume === 0) return "volumeMute";
  return s.volume < 50 ? "volumeLow" : "volume";
}

function label(s) {
  if (!s?.available) return "Volumen: sin sonido en este equipo";
  return s.muted ? `Volumen: en silencio (${s.volume} %)` : `Volumen: ${s.volume} %`;
}

export async function refreshSound() {
  try {
    const r = await fetch("/sound", { cache: "no-store" });
    if (r.status === 423) return sound;
    sound = r.ok ? await r.json() : null;
  } catch { sound = null; }
  draw();
  return sound;
}

function draw() {
  const button = document.getElementById("tray-vol");
  // Drawn again only when it changes (N13 compares screenshots pixel by pixel).
  if (button && button.dataset.drawn !== label(sound)) {
    button.dataset.drawn = label(sound);
    button.replaceChildren(icon(iconName(sound), 18));
    button.setAttribute("aria-label", label(sound));
    button.title = label(sound);
    button.className = "tray-btn" + (sound?.available ? "" : " off");
  }
  for (const p of [...panels]) {
    if (p.isConnected) p.draw();
    else panels.delete(p);
  }
}

/** Sets the volume and the silence on the machine (the last of quick changes wins). */
async function send(change) {
  sound = { ...(sound || {}), ...change };
  draw();
  const body = JSON.stringify(change);
  sending = body;
  try {
    const r = await fetch("/sound", { method: "POST", headers: { "Content-Type": "application/json" }, body });
    if (sending === body && r.ok) sound = await r.json();
  } catch { /* the next look at it says how it is */ }
  draw();
}

async function tryIt(say) {
  let r = null;
  try { r = await fetch("/sound/test", { method: "POST" }); } catch { /* no server */ }
  say.textContent = r?.ok ? "Sonando…" : "No he podido hacerlo sonar.";
  setTimeout(() => { if (say.textContent === "Sonando…") say.textContent = ""; }, 1500);
}

/** The volume's controls: its bar, the silence and «Probar sonido». */
export function soundControls(el) {
  const box = el("div", { class: "sound-controls" });
  const say = el("p", { class: "muted", role: "status" });
  const bar = el("input", { type: "range", min: "0", max: "100", step: "1", class: "volume-bar", "aria-label": "Volumen" });
  let timer = null;
  bar.addEventListener("input", () => {
    value.textContent = `${bar.value} %`;
    clearTimeout(timer);
    timer = setTimeout(() => send({ volume: Number(bar.value) }), 120);
  });
  bar.addEventListener("change", () => { clearTimeout(timer); send({ volume: Number(bar.value) }); });
  const value = el("span", { class: "volume-value mono" });
  const mute = el("button", { class: "tray-btn volume-mute", type: "button", on: { click: () => send({ muted: !sound?.muted }) } });
  const test = el("button", { class: "btn", type: "button", text: "Probar sonido", on: { click: () => tryIt(say) } });
  box.draw = () => {
    const on = !!sound?.available;
    if (document.activeElement !== bar) bar.value = String(sound?.volume ?? 0);
    value.textContent = on ? `${sound.volume} %` : "—";
    const glyph = sound?.muted ? "volumeMute" : "volume";
    if (mute.dataset.glyph !== glyph) {
      mute.dataset.glyph = glyph;
      mute.replaceChildren(icon(glyph, 18));
    }
    mute.setAttribute("aria-label", sound?.muted ? "Quitar el silencio" : "Silenciar");
    mute.setAttribute("aria-pressed", String(!!sound?.muted));
    for (const c of [bar, mute, test]) c.disabled = !on;
    if (!on) say.textContent = "Este equipo no tiene sonido, o su servidor de sonido no contesta.";
    else if (say.textContent.startsWith("Este equipo")) say.textContent = "";
  };
  box.append(el("div", { class: "row volume-row" }, mute, bar, value), el("div", { class: "row" }, test), say);
  panels.add(box);
  box.draw();
  return box;
}

/** The tray's volume: its icon, and a press opens its controls over the desktop. */
export function initSound(el) {
  const button = document.getElementById("tray-vol");
  const flyout = el("section", { id: "sound-panel", class: "flyout right", hidden: "", "aria-label": "Volumen" },
    el("h3", { text: "Volumen" }), soundControls(el));
  document.body.append(flyout);
  button.addEventListener("click", (e) => {
    e.stopPropagation();
    flyout.hidden = !flyout.hidden;
    if (!flyout.hidden) {
      document.getElementById("center").hidden = true;
      refreshSound();
    }
  });
  document.addEventListener("click", (e) => {
    // The path the click took (its target may be gone by now: the controls draw again on a click).
    const path = e.composedPath();
    if (!flyout.hidden && !path.includes(flyout) && !path.includes(button)) flyout.hidden = true;
  });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") flyout.hidden = true; });
  refreshSound();
  setInterval(refreshSound, 30000);
}
