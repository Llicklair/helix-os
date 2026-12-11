// Hélix shell prototype: the local profile's desktop, in a browser for now.
//
// Everything on screen comes from a declarative composition (ui/composition.json): theme,
// wallpaper, pinned apps, desktop icons, open windows, the capabilities granted to each
// app. What you change yourself (in Ajustes) applies at once, with an undo; what the agent
// suggests comes as a proposal, before → after, and waits for your approval. Every change
// is recorded and can be undone. Anything can be asked "what is this and why is it here?",
// and the immune system's state comes live from helix. Text from the system or the audit
// log goes in as text, never as HTML.
//
// The lock is the shell server's (session.js): while it is locked, nothing of this desktop
// loads. The first time, the assistant of the first boot covers it (setup.js, hito I). Notifications are kept on the machine (/notifications), alarms and timers too
// (clock.js), and everything can be done with the keyboard.
import { initClock } from "./clock.js";
import { initTime } from "./datetime.js";
import { icon } from "./icons.js";
import { makeApps, plain } from "./apps.js";
import { initNetwork } from "./network.js";
import { askPower, initPower } from "./power.js";
import { initSound } from "./sound.js";
import { lockedByServer, lockNow, logout, sessionInfo, startLocked, watchUse } from "./session.js";
import { startSetup } from "./setup.js";
import { flush, initVfs, vfs } from "./vfs.js";
import { findSoon, initFiles, openPath, realFiles } from "./files.js";
import { initTerminal } from "./terminal.js";
import { initWindows, launchNative } from "./windows.js";

const $ = (id) => document.getElementById(id);

/** Builds an element: el("div", { class, text, on: { click } }, ...children). */
function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null) continue;
    if (k === "class") e.className = v;
    else if (k === "text") e.textContent = v;
    else if (k === "value") e.value = v;
    else if (k === "on") for (const [ev, fn] of Object.entries(v)) e.addEventListener(ev, fn);
    else e.setAttribute(k, v);
  }
  for (const kid of kids.flat()) if (kid !== null && kid !== undefined && kid !== false) e.append(kid);
  return e;
}

const LEVELS = { log: "registrar", watch: "vigilar", limit: "limitar", isolate: "aislar", blocked: "bloqueado" };
const RANK = { log: 1, watch: 2, limit: 3, isolate: 4 };
const COLORS = { verde: "#4fc3a1", azul: "#5aa9ff", naranja: "#f0a35e", morado: "#b48cff", rosa: "#ff8fc0", amarillo: "#e3c341", rojo: "#ff7272" };
const WALLPAPERS = { aurora: "Aurora", helix: "Hélice", night: "Noche", forest: "Bosque", sand: "Arena" };
const HEX = /^#[0-9a-fA-F]{6}$/;

let comp = null;
let live = { connected: false };
const windows = new Map();   // app id -> { win, update }
let z = 10;
let notified = null;         // audit seqs already turned into notifications
let sawLearning = false;     // this page saw the first boot learning: tell when it is done
// The notifications, newest first, as the machine keeps them (H5); and "do not disturb".
let notifications = [];
let dnd = false;
let notesPending = null;

// --- The system interface the apps use ---------------------------------------------------
const sys = {
  el, COLORS, WALLPAPERS,
  get live() { return live; },
  comp: () => comp,
  app: (id) => APPS[id],
  openIds: () => [...windows.keys()],
  layout: () => [...windows.entries()].map(([app, { win }]) => ({ app, x: win.offsetLeft, y: win.offsetTop, w: win.offsetWidth, h: win.offsetHeight })),
  history: () => getJSON("/history"),
  defaultComp: () => getJSON("/composition?default=1"),
  badge: (level) => el("span", { class: "badge " + (level || "other"), text: LEVELS[level] || level || "—" }),
  openApp: (...a) => openApp(...a),
  explain: (s) => explain(s),
  watcher: () => watcher(),
  learnedReport: () => learnedReport(),
  clock: (secs) => clock(secs),
  immuneSummary: () => immuneSummary(),
  immuneHeadline: () => immuneHeadline(),
  applyDirect: (after, why) => applyDirect(after, why),
  proposeReplace: (title, why, after) => showProposal(title, why, after),
  notify: (n) => notify(n),
};
const APPS = makeApps(sys);

// --- Composition: changes, proposals, undo -------------------------------------------------
async function getJSON(url) { return (await fetch(url, { cache: "no-store" })).json(); }

async function save(after, why) {
  const r = await fetch("/composition", { method: "PUT", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ composition: after, who: "tú", why }) });
  if (!r.ok) throw new Error("no se pudo guardar la composición");
  comp = after;
  render();
}

/** A change you make yourself: applied at once, recorded, with an undo at hand. */
async function applyDirect(after, why) {
  const before = comp;
  await save(after, why);
  notify({ title: "Cambio aplicado", text: why, actions: [["Deshacer", () => save(before, `deshacer «${why}»`)]], quiet: true });
}

function flatten(obj, prefix = "", out = {}) {
  if (obj && typeof obj === "object" && !Array.isArray(obj)) {
    for (const [k, v] of Object.entries(obj)) flatten(v, prefix ? `${prefix}.${k}` : k, out);
  } else out[prefix] = JSON.stringify(obj);
  return out;
}

function diff(before, after) {
  const a = flatten(before), b = flatten(after);
  return [...new Set([...Object.keys(a), ...Object.keys(b)])].sort()
    .filter((k) => a[k] !== b[k]).map((k) => ({ path: k, old: a[k], new: b[k] }));
}

/** What the agent suggests: shown before → after; nothing changes until you approve it. */
function proposalCard(title, why, after) {
  const changes = diff(comp, after);
  if (!changes.length) return el("p", { text: "Eso ya es así: no cambia nada." });
  const box = el("div", { class: "proposal" },
    el("h3", { text: title }),
    el("p", { class: "muted", text: "Te lo propongo: no cambia nada hasta que lo apruebes, y luego se puede deshacer." }),
    el("div", { class: "diff" }, changes.map((c) => el("div", {},
      el("span", { text: c.path + ": " }),
      c.old !== undefined ? el("span", { class: "old", text: c.old }) : el("span", { class: "muted", text: "(nada)" }),
      el("span", { text: " → " }),
      c.new !== undefined ? el("span", { class: "new", text: c.new }) : el("span", { class: "muted", text: "(se quita)" })))));
  box.append(el("div", { class: "row" },
    el("button", { class: "btn primary", type: "button", text: "Aplicar", on: { click: async () => {
      await save(after, why); box.replaceWith(el("p", { text: "Hecho. Queda en el historial y se puede deshacer." })); } } }),
    el("button", { class: "btn", type: "button", text: "Descartar", on: { click: () => box.replaceWith(el("p", { class: "muted", text: "Descartado." })) } })));
  return box;
}

function showProposal(title, why, after) {
  closeStart();
  openSearch();
  showInSearch(proposalCard(title, why, after));
}

// --- Rendering the desktop from the composition ---------------------------------------------
function render() {
  const root = document.documentElement;
  root.dataset.mode = comp.theme?.mode === "light" ? "light" : "dark";
  root.dataset.bar = comp.bar?.position === "top" ? "top" : "bottom";
  root.dataset.wallpaper = WALLPAPERS[comp.theme?.wallpaper] ? comp.theme.wallpaper : "aurora";
  // ?fx=full|light and ?still override the composition, to measure what each effect costs.
  const q = new URLSearchParams(location.search);
  root.dataset.effects = (q.get("fx") || comp.theme?.effects) === "full" ? "full" : "light";
  if (q.has("still")) root.dataset.still = "";
  root.style.setProperty("--accent", HEX.test(comp.theme?.accent || "") ? comp.theme.accent : COLORS.verde);
  renderDesktopIcons();
  renderTaskbar();
  renderStartApps();
  for (const w of windows.values()) w.update?.();
}

function renderDesktopIcons() {
  $("icons").replaceChildren(...(comp.desktop || []).filter((id) => APPS[id]).map((id) => el("button", {
    class: "desk-icon", type: "button", title: APPS[id].purpose,
    on: { dblclick: () => openApp(id), keydown: (e) => { if (e.key === "Enter") openApp(id); } } },
    el("span", { class: "desk-glyph" }, icon(APPS[id].icon, 30)), el("span", { text: APPS[id].name }))));
}

function renderTaskbar() {
  const ids = [...new Set([...(comp.pinned || []), ...windows.keys()])].filter((id) => APPS[id]);
  $("task-apps").replaceChildren(...ids.map((id) => el("button", {
    class: "task" + (windows.has(id) ? " open" : "") + (windows.get(id)?.win.classList.contains("focused") ? " active" : ""),
    type: "button", "data-label": APPS[id].name, "aria-label": APPS[id].name, on: { click: () => taskClick(id) } }, icon(APPS[id].icon, 22))));
  // The HUD names what you are working in, like a menu bar.
  const focused = [...windows.entries()].find(([, w]) => w.win.classList.contains("focused") && !w.win.classList.contains("minimized"));
  $("hud-title").textContent = focused ? APPS[focused[0]].name : "";
}

function renderStartApps() {
  const tile = (id) => el("button", { class: "tile", type: "button", on: { click: () => { closeStart(); openApp(id); } } },
    icon(APPS[id].icon, 26), el("span", { text: APPS[id].name }));
  $("start-pinned").replaceChildren(...(comp.pinned || []).filter((id) => APPS[id]).map(tile));
  $("start-all").replaceChildren(...Object.keys(APPS).filter((id) => !(comp.pinned || []).includes(id)).map(tile));
  $("start-user").textContent = comp.user || "tú";
  for (const a of document.querySelectorAll(".avatar")) a.textContent = (comp.user || "?").charAt(0).toUpperCase();
}

function taskClick(id) {
  const w = windows.get(id);
  if (!w) return openApp(id);
  if (w.win.classList.contains("minimized") || !w.win.classList.contains("focused")) {
    w.win.classList.remove("minimized");
    focus(id);
  } else {
    w.win.classList.add("minimized");
    w.win.classList.remove("focused");
    renderTaskbar();
  }
}

// --- Windows ----------------------------------------------------------------------------------
function focus(id) {
  for (const [k, w] of windows) w.win.classList.toggle("focused", k === id);
  const w = windows.get(id);
  if (w) w.win.style.zIndex = String(++z);
  renderTaskbar();
}

function granted(id) {
  const have = comp.grants?.[id] || [];
  return APPS[id].caps.every((c) => have.includes(c));
}

function askGrant(id, then) {
  const app = APPS[id];
  const box = el("div", { class: "dialog-box", role: "dialog", "aria-label": "Permiso" },
    el("div", { class: "with-icon big" }, icon(app.icon, 28), el("h2", { text: `${app.name} pide permiso` })),
    el("p", { text: `Quiere: ${app.caps.join(", ")}.` }),
    el("p", { class: "muted", text: "En Hélix nada tiene permiso para nada salvo que tú se lo concedas. Puedes retirarlo cuando quieras en Ajustes › Privacidad y permisos." }),
    el("div", { class: "row" },
      el("button", { class: "btn primary", type: "button", text: "Permitir", on: { click: async () => {
        $("dialog").hidden = true;
        const c = structuredClone(comp);
        c.grants = { ...(c.grants || {}), [id]: [...app.caps] };
        await save(c, `conceder a ${app.name}: ${app.caps.join(", ")}`);
        then();
      } } }),
      el("button", { class: "btn", type: "button", text: "Ahora no", on: { click: () => { $("dialog").hidden = true; } } })));
  $("dialog").replaceChildren(box);
  $("dialog").hidden = false;
  // The keyboard reaches it: the focus on «Ahora no», the answer that grants nothing, so that an
  // Enter meant for something else never gives a permission; Shift+Tab is «Permitir». Without a
  // focus here, the dialog could only be answered with the pointer (seen on 2026-12-10, N14).
  box.querySelector(".row .btn:not(.primary)").focus();
}

function openApp(id, geom, arg) {
  const app = APPS[id];
  if (!app) return;
  // J1: the machine's own program (helix-web for the globe), where serve.py can open it.
  if (app.native && launchNative(app.native, app.name)) return;
  if (windows.has(id) && !arg) {
    windows.get(id).win.classList.remove("minimized");
    return focus(id);
  }
  if (windows.has(id)) closeApp(id);
  if (app.needsGrant && !granted(id)) return askGrant(id, () => openApp(id, geom, arg));
  const area = $("windows").getBoundingClientRect();
  const n = windows.size;
  const g = geom || { x: Math.max(20, area.width / 2 - 340 + n * 30), y: Math.max(16, 50 + n * 26), w: 680, h: 460 };
  const body = el("div", { class: "body" });
  const win = el("section", { class: "window", "aria-label": app.name },
    el("div", { class: "titlebar" },
      icon(app.icon, 16),
      el("h2", { text: app.name }),
      el("button", { class: "why", type: "button", title: "¿Qué es esto y por qué está aquí?", text: "?", on: { click: () => explain({ type: "app", id }) } }),
      el("span", { class: "spacer" }),
      el("button", { class: "ctl", type: "button", "aria-label": "Minimizar", on: { click: () => { win.classList.add("minimized"); win.classList.remove("focused"); renderTaskbar(); } } }, icon("minimize", 14)),
      el("button", { class: "ctl", type: "button", "aria-label": "Maximizar", on: { click: () => toggleMax(win) } }, icon("maximize", 13)),
      el("button", { class: "ctl close", type: "button", "aria-label": "Cerrar", on: { click: () => closeApp(id) } }, icon("close", 14))),
    body);
  Object.assign(win.style, { left: g.x + "px", top: g.y + "px", width: g.w + "px", height: g.h + "px" });
  win.addEventListener("pointerdown", () => focus(id));
  // Tab into a window brings it to the front, as a click does.
  win.addEventListener("focusin", () => { if (!win.classList.contains("focused")) focus(id); });
  drag(win);
  $("windows").append(win);
  const update = app.mount(body, sys, arg);
  windows.set(id, { win, update });
  focus(id);
  update?.();
}

function closeApp(id) {
  windows.get(id)?.win.remove();
  windows.delete(id);
  renderTaskbar();
}

function toggleMax(win) {
  if (win.dataset.restore) {
    Object.assign(win.style, JSON.parse(win.dataset.restore));
    delete win.dataset.restore;
    win.classList.remove("maxed");
  } else {
    win.dataset.restore = JSON.stringify({ left: win.style.left, top: win.style.top, width: win.style.width, height: win.style.height });
    Object.assign(win.style, { left: "0px", top: "0px", width: "100%", height: "100%" });
    win.classList.add("maxed");
  }
}

/** Drag by the title bar; let go at a side edge to fill that half, at the top to maximize. */
function drag(win) {
  const bar = win.querySelector(".titlebar");
  bar.addEventListener("dblclick", (e) => { if (!e.target.closest("button")) toggleMax(win); });
  bar.addEventListener("pointerdown", (e) => {
    if (e.target.closest("button")) return;
    const area = $("windows").getBoundingClientRect();
    if (win.dataset.restore) toggleMax(win);
    const start = { x: e.clientX, y: e.clientY, left: win.offsetLeft, top: win.offsetTop };
    bar.setPointerCapture(e.pointerId);
    // Where the window would land if let go here: a half, the whole surface, or nowhere.
    const target = (cx, cy) => {
      const x = cx - area.left, y = cy - area.top;
      if (x < 12) return { left: 0, top: 0, width: area.width / 2, height: area.height };
      if (x > area.width - 12) return { left: area.width / 2, top: 0, width: area.width / 2, height: area.height };
      if (y < 6) return { left: 0, top: 0, width: area.width, height: area.height };
      return null;
    };
    const snap = $("snap");
    const move = (m) => {
      const left = Math.min(Math.max(start.left + m.clientX - start.x, -win.offsetWidth + 80), area.width - 80);
      const top = Math.min(Math.max(start.top + m.clientY - start.y, 0), area.height - 40);
      Object.assign(win.style, { left: left + "px", top: top + "px" });
      const t = target(m.clientX, m.clientY);
      snap.hidden = !t;
      if (t) Object.assign(snap.style, { left: t.left + "px", top: t.top + "px", width: t.width + "px", height: t.height + "px" });
    };
    const up = (u) => {
      bar.removeEventListener("pointermove", move);
      bar.removeEventListener("pointerup", up);
      snap.hidden = true;
      const x = u.clientX - area.left, y = u.clientY - area.top;
      const half = { width: area.width / 2 + "px", height: area.height + "px", top: "0px" };
      if (x < 12) Object.assign(win.style, half, { left: "0px" });
      else if (x > area.width - 12) Object.assign(win.style, half, { left: area.width / 2 + "px" });
      else if (y < 6) toggleMax(win);
    };
    bar.addEventListener("pointermove", move);
    bar.addEventListener("pointerup", up);
  });
}

// --- Explainer: "what is this and why is it here?" ---------------------------------------------
function explain(subject) {
  const dl = (pairs) => el("dl", {}, pairs.flatMap(([k, v]) => [el("dt", { text: k }), el("dd", { text: v })]));
  let title, body;
  if (subject.type === "app") {
    const app = APPS[subject.id];
    const why = windows.has(subject.id) ? "La abriste tú." : (comp.pinned || []).includes(subject.id) ? "Está anclada en tu barra de tareas." : "Está instalada en este escritorio.";
    title = app.name;
    body = dl([["Para qué", app.purpose], ["Responde", app.responsible],
      ["Puede", app.caps.join(", ") + (app.needsGrant ? (granted(subject.id) ? " (lo permitiste tú)" : " (aún no lo has permitido)") : "")],
      ["Por qué está aquí", why]]);
  } else if (subject.type === "entry") {
    const e = subject.entry;
    title = e.level ? `${e.program} (pid ${e.pid}) → ${LEVELS[e.level] || e.level}` : "Bloqueado por la ley";
    body = dl([["Qué pasó", e.text], ["Cuándo", new Date(e.time_ms).toLocaleTimeString("es-ES")],
      ["Quién lo decidió", e.kind === "escalation" ? "el sistema inmune (la IA solo endurece: nunca relaja una medida)"
        : "la ley del sistema, en el kernel, antes de que la llamada surtiera efecto"],
      ["Y ahora", "Relajar una medida lo decide una persona y con un motivo, que queda en la auditoría."]]);
  } else if (subject.type === "process") {
    const last = (live.audit || []).filter((e) => e.pid === subject.pid).at(-1);
    title = `${subject.program} (pid ${subject.pid})`;
    body = dl([["Nivel", LEVELS[subject.level] || subject.level],
      ["Por qué", last ? last.text : "No hay explicación en la parte de la auditoría que se ve."],
      ["Lo vigila", "el sistema inmune (helix watch)"]]);
  } else {
    title = "Sistema inmune";
    body = el("p", { text: immuneSummary() });
  }
  $("dialog").replaceChildren(el("div", { class: "dialog-box", role: "dialog", "aria-label": "¿Qué es esto?" },
    el("h2", { text: title }), body,
    el("button", { class: "btn", type: "button", text: "Cerrar", on: { click: () => { $("dialog").hidden = true; } } })));
  $("dialog").hidden = false;
}

// --- Live state, the tray and notifications --------------------------------------------------------
function watcher() {
  const st = live.status;
  if (!live.connected) return { state: "sin conectar" };
  const running = !!st && live.now_ms - st.time_ms < 4000;
  // The first boot learns before it watches (start.sh): until the watcher runs, say so.
  if (!running && live.learning) {
    const l = live.learning;
    const elapsed = Math.min(l.secs, Math.max(0, (live.now_ms - l.started_ms) / 1000));
    return { state: "aprendiendo", learning: { ...l, elapsed, done: !!l.done_ms } };
  }
  if (!st) return { state: "sin estado" };
  const strong = (st.escalated || []).filter(([, , l]) => RANK[l] >= RANK.limit);
  return { state: running ? "en marcha" : "parado", running, strong, st };
}

/** "1 intento", "3 intentos": a count and its noun, in agreement. */
function counted(n, one, many) { return `${n} ${n === 1 ? one : many}`; }

function clock(secs) {
  const s = Math.round(secs);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** What the first boot learned (learn.txt, as `helix learn` writes it), or null. */
function learnedReport() {
  const l = live.learned;
  if (!l) return null;
  const m = (l.lines[0] || "").match(/learned (\d+) traces \((\d+) set aside for calibration\), (\d+) lineages, (\d+) programs/);
  const programs = l.lines.map((line) => line.match(/^\s+(\S+)\s+(\d+) traces\s+(\d+) syscalls/)).filter(Boolean)
    .map(([, name, traces, syscalls]) => ({ name, traces: +traces, syscalls: +syscalls }));
  return { time_ms: l.time_ms, traces: m ? +m[1] : null, heldOut: m ? +m[2] : null, lineages: m ? +m[3] : null, count: m ? +m[4] : null, programs };
}

function compact(n) {
  return n >= 1e6 ? `${(n / 1e6).toLocaleString("es-ES", { maximumFractionDigits: 1 })} M` : n >= 1e3 ? `${Math.round(n / 1e3)} mil` : String(n);
}

/** How Hélix is, in a few words. */
function immuneHeadline() {
  const w = watcher();
  if (w.learning) return w.learning.done ? "Ya he aprendido: empiezo a vigilar" : "Estoy aprendiendo cómo es este equipo";
  if (!w.st) return "No estoy conectado";
  if (!w.running) return "Estoy parado";
  return w.strong.length ? "He tenido que actuar" : "Todo en calma";
}

/** What Hélix says about itself, in the first person. */
function immuneSummary() {
  const w = watcher();
  if (w.learning) {
    const l = w.learning;
    if (l.done) return "Ya sé qué es lo normal aquí. En unos segundos empiezo a vigilar con lo aprendido.";
    return `Es el primer arranque: llevo ${clock(l.elapsed)} de ${clock(l.secs)} mirando qué hace normalmente este equipo. Mientras, las reglas siguen bloqueando en el kernel.`;
  }
  if (!w.st) return "No veo el sistema inmune de este equipo.";
  if (!w.running) return "El sistema inmune no está en marcha: ahora mismo no vigilo nada.";
  const c = w.st.counters;
  const seen = `He revisado ${compact(c.syscalls)} llamadas`;
  const blocks = c.policy_blocks ? ` y he bloqueado ${counted(c.policy_blocks, "intento", "intentos")} de saltarse las reglas` : "";
  if (w.strong.length) return `${seen}${blocks}. Tengo ${counted(w.strong.length, "programa frenado o congelado", "programas frenados o congelados")}: míralo en Seguridad.`;
  return `${seen}${blocks}${c.policy_blocks ? "" : " y no he tenido que intervenir"}.`;
}

function coreState() {
  const w = watcher();
  if (w.learning) return "learn";
  if (!w.running) return "off";
  if (w.strong.length) return "alert";
  return (w.st.escalated || []).some(([, , l]) => l === "watch") ? "watch" : "calm";
}

/** ampliacion.md, Z1: what is on the page is put again only when it is something else. Without
 *  compositing, each change paints its part of the page again, and all that is under it. */
function put(id, text) { const e = $(id); if (e.textContent !== text) e.textContent = text; }
function classed(e, name) { if (e.className !== name) e.className = name; }
/** Whether `e` shows `key` already; if not, it will (the caller draws it). */
function drawn(e, key) {
  if (e.dataset.drawn === key) return true;
  e.dataset.drawn = key;
  return false;
}

function renderWidgets() {
  // The clock and the date: datetime.js (ampliacion.md, S2).
  const state = coreState();
  for (const id of ["w-core-orb", "dock-core-orb"]) classed($(id), "core" + (id === "dock-core-orb" ? " small" : "") + (state === "calm" ? "" : " " + state));
  classed($("pulse"), "pulse" + (state === "calm" || state === "watch" ? "" : " " + state));
  put("w-core-head", immuneHeadline());
  put("w-core-say", immuneSummary());
  const c = live.status?.counters;
  const stat = (cls, n, label) => el("span", { class: "stat " + cls }, el("b", { text: String(n || 0) }), el("span", { text: label }));
  const learning = watcher().learning;
  const share = learning ? (learning.done ? 1 : learning.elapsed / learning.secs) : null;
  const counts = c ? [...["log", "watch", "limit", "isolate"].map((l) => c.escalations?.[l] || 0), c.policy_blocks || 0] : [];
  if (drawn($("w-core-stats"), learning ? `learning ${share.toFixed(3)}` : counts.join(" "))) return;
  if (learning) return $("w-core-stats").replaceChildren(progress(share));
  $("w-core-stats").replaceChildren(...(c ? [
    ...["log", "watch", "limit", "isolate"].map((l) => stat(l, c.escalations?.[l], LEVELS[l])),
    stat("blocked", c.policy_blocks, "bloqueos"),
  ] : []));
}

/** A thin bar, `share` of it full (0 to 1). */
function progress(share) {
  const bar = el("span", { class: "progress", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(Math.round(share * 100)) },
    el("span", {}));
  bar.firstChild.style.width = `${(share * 100).toFixed(1)}%`;   // CSSOM: the CSP allows it
  return bar;
}

/** Notifications are kept on this machine (H5): read back at start, written after a change. */
async function loadNotifications() {
  try {
    const r = await fetch("/notifications", { cache: "no-store" });
    if (r.ok) {
      const v = await r.json();
      notifications = Array.isArray(v.items) ? v.items : [];
      dnd = !!v.dnd;
    }
  } catch { /* no server: they live in this page only */ }
}

/** Written at once (they are few): one about to be lost to a power-off is still kept. Changes
 *  made in the same instant go as one write. */
function saveNotifications() {
  clearTimeout(notesPending);
  notesPending = setTimeout(() => {
    fetch("/notifications", { method: "PUT", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ items: notifications.slice(0, 200), dnd }) }).catch(() => { /* the next change tries again */ });
  }, 0);
}

function notify({ title, text, actions = [], alert = false, quiet = false }) {
  if (!quiet) {
    notifications.unshift({ id: Date.now().toString(36) + Math.random().toString(36).slice(2, 6), title, text, alert, time: Date.now(), read: false });
    notifications.splice(200);
    saveNotifications();
    if (!$("center").hidden) renderCenter();
  }
  // "Do not disturb": kept in the centre, without popping up.
  if (dnd && !quiet) return renderTray();
  const t = el("div", { class: "toast" + (alert ? " alert" : "") },
    el("strong", { text: title }), el("p", { text: text.length > 200 ? text.slice(0, 200) + "…" : text }),
    el("div", { class: "row" }, actions.map(([label, fn]) => el("button", { class: "btn", type: "button", text: label, on: { click: () => { fn(); t.remove(); } } })),
      el("button", { class: "btn", type: "button", text: "Cerrar", on: { click: () => t.remove() } })));
  $("toasts").prepend(t);
  while ($("toasts").children.length > 3) $("toasts").lastChild.remove();
  setTimeout(() => t.remove(), alert ? 15000 : 7000);
  renderTray();
}

function renderTray() {
  const w = watcher();
  const shield = $("tray-shield");
  const alarmed = w.running && w.strong?.length > 0;
  if (!drawn(shield, alarmed ? "shieldAlert" : "shield")) shield.replaceChildren(icon(alarmed ? "shieldAlert" : "shield", 18));
  classed(shield, "tray-btn" + (alarmed ? " alert" : w.running ? " ok" : w.learning ? " learn" : " off"));
  shield.title = alarmed ? `Seguridad: ${counted(w.strong.length, "aviso", "avisos")}` : w.running ? "Seguridad: protegido"
    : w.learning ? "Seguridad: aprendiendo (primer arranque); las reglas ya bloquean" : "Seguridad: parado o sin conectar";
  const count = notifications.filter((n) => !n.read).length;
  put("tray-bell-count", count ? String(Math.min(count, 99)) : "");
  $("tray-bell").setAttribute("aria-label", `Notificaciones: ${count} sin leer${dnd ? ", no molestar" : ""}`);
  renderWidgets();
}

function renderCenter() {
  $("center-dnd").checked = dnd;
  const changed = () => { saveNotifications(); renderCenter(); renderTray(); };
  $("center-list").replaceChildren(...(notifications.length ? notifications.map((n) => el("li", { class: (n.alert ? "alert" : "") + (n.read ? " read" : "") },
    el("strong", { text: n.title }), el("span", { class: "muted", text: new Date(n.time).toLocaleString("es-ES", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }) }),
    el("p", { text: n.text }),
    el("div", { class: "row" },
      n.read ? null : el("button", { class: "link", type: "button", text: "Marcar como leída", on: { click: () => { n.read = true; changed(); } } }),
      el("button", { class: "link", type: "button", text: "Borrar", on: { click: () => { notifications = notifications.filter((x) => x !== n); changed(); } } }))))
    : [el("li", { class: "muted", text: "No hay notificaciones." })]));
}

async function poll() {
  try {
    const r = await fetch("/state", { cache: "no-store" });
    if (r.status === 423) return lockedByServer(comp?.user);
    live = await r.json();
  } catch { live = { connected: false }; }
  const w = watcher();
  if (w.learning) sawLearning = true;
  else if (sawLearning && w.running) {
    sawLearning = false;
    const r = learnedReport();
    const what = r?.programs.length ? ` (${r.programs.map((p) => p.name).join(", ")})` : "";
    notify({ title: "Hélix · ya conozco este equipo", text: `He aprendido lo propio de este equipo${what}. Desde ahora vigilo: lo que se salga de ahí lo freno y te explico por qué.`,
      actions: [["Ver Seguridad", () => openApp("security")]] });
  }
  const entries = live.audit || [];
  if (notified === null) notified = new Set(entries.map((e) => e.seq)); // old news is not news
  for (const e of entries) {
    if (notified.has(e.seq)) continue;
    notified.add(e.seq);
    const blocked = e.kind === "policy" && e.text.includes("BLOCKED");
    if (!blocked && !(RANK[e.level] >= RANK.watch)) continue;
    const text = plain(e) || e.text;
    notify({ title: blocked ? "Hélix · bloqueado" : `Hélix · ${LEVELS[e.level]}`, text, alert: blocked || RANK[e.level] >= RANK.limit,
      actions: [["¿Por qué?", () => explain({ type: "entry", entry: e })], ["Ver Seguridad", () => openApp("security")]] });
  }
  renderTray();
  for (const w of windows.values()) w.update?.();
}

// --- Start menu and the agent -----------------------------------------------------------------------
function norm(s) { return s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/[¿?¡!.,]/g, "").trim(); }
function findApp(words) {
  const w = norm(words);
  return Object.keys(APPS).find((id) => APPS[id].aliases.some((a) => w.includes(norm(a))));
}
const answer = (text) => el("p", { text });

function withComp(change) { const c = structuredClone(comp); change(c); return c; }

/** A request becomes an answer, an action that changes nothing, or a proposal to approve. */
function understand(raw) {
  const s = norm(raw);
  let m;
  if (/^(cierra|cerrar|salir de)( la)? sesion$/.test(s)) { askLogout(); return null; }
  if (/^(apaga|apagar)( el equipo| el ordenador)?$/.test(s)) { askPower("poweroff"); return null; }
  if (/^(reinicia|reiniciar)( el equipo| el ordenador)?$/.test(s)) { askPower("reboot"); return null; }
  if (/^(acerca de|sobre)( este equipo| mi equipo| el equipo)?$|^que equipo (es|tengo)$/.test(s)) { closeStart(); closeSearch(); openApp("settings", undefined, { page: "about" }); return null; }
  if (!s || s === "ayuda") return answer("Prueba: «abre notas», «tema claro», «acento azul», «fondo bosque», «barra arriba», «ancla terminal», «desancla navegador», «¿qué pasa?», «¿qué es seguridad?».");
  if ((m = s.match(/^(abre|abrir|lanza|muestra|ensename|quiero)\s+(.+)$/)) && findApp(m[2])) { closeStart(); closeSearch(); openApp(findApp(m[2])); return null; }
  if ((m = s.match(/^(cierra|cerrar)\s+(.+)$/)) && findApp(m[2])) { const id = findApp(m[2]); closeApp(id); return answer(`Cerrado: ${APPS[id].name}.`); }
  if ((m = s.match(/^(tema|modo)\s+(oscuro|claro)$/))) return proposalCard(`Modo ${m[2]}`, `modo ${m[2]}`, withComp((c) => { c.theme.mode = m[2] === "claro" ? "light" : "dark"; }));
  if ((m = s.match(/^(acento|color)\s+(\S+)$/)) && (COLORS[m[2]] || HEX.test(m[2]))) return proposalCard(`Acento ${m[2]}`, `acento ${m[2]}`, withComp((c) => { c.theme.accent = COLORS[m[2]] || m[2]; }));
  if ((m = s.match(/^fondo\s+(\S+)$/))) {
    const k = Object.keys(WALLPAPERS).find((w) => norm(WALLPAPERS[w]) === m[1]);
    if (k) return proposalCard(`Fondo ${WALLPAPERS[k]}`, `fondo ${WALLPAPERS[k]}`, withComp((c) => { c.theme.wallpaper = k; }));
  }
  if ((m = s.match(/^barra\s+(arriba|abajo)$/))) return proposalCard(`Barra ${m[1]}`, `barra ${m[1]}`, withComp((c) => { c.bar.position = m[1] === "arriba" ? "top" : "bottom"; }));
  if ((m = s.match(/^(ancla|fija|pon)\s+(.+)$/)) && findApp(m[2])) {
    const id = findApp(m[2]);
    return proposalCard(`Anclar ${APPS[id].name} a la barra`, `anclar ${APPS[id].name}`, withComp((c) => { c.pinned = [...new Set([...(c.pinned || []), id])]; }));
  }
  if ((m = s.match(/^(desancla|quita|saca)\s+(.+)$/)) && findApp(m[2])) {
    const id = findApp(m[2]);
    return proposalCard(`Desanclar ${APPS[id].name}`, `desanclar ${APPS[id].name}`, withComp((c) => { c.pinned = (c.pinned || []).filter((p) => p !== id); }));
  }
  if (/^(que pasa|estado|como va|como esta todo|hay algo raro|estoy seguro)/.test(s)) return answer(`${immuneHeadline()}. ${immuneSummary()}`);
  if ((m = s.match(/^(que es|para que sirve|por que esta)\s+(.+)$/)) && findApp(m[2])) { closeStart(); closeSearch(); explain({ type: "app", id: findApp(m[2]) }); return null; }
  return answer("Todavía no entiendo eso: el agente es de reglas, sin modelo. Con un modelo local entenderá lenguaje natural, y seguirá proponiéndote los cambios en vez de hacerlos. Escribe «ayuda».");
}

function openStart() {
  $("start").hidden = false;
  document.body.classList.add("launcher");
  $("center").hidden = true;
  $("start-input").focus();
}
function closeStart() { document.body.classList.remove("launcher"); $("start").hidden = true; $("power-menu").hidden = true; $("start-input").value = ""; $("start-result").replaceChildren(); filterStart(""); }

function filterStart(q) {
  const s = norm(q);
  for (const tile of document.querySelectorAll("#start .tile")) tile.hidden = s && !norm(tile.textContent).includes(s);
}

// --- The search bar (bottom left): apps, your files, and Hélix --------------------------------------
const COMMAND = /^(abre|abrir|lanza|cierra|cerrar|tema|modo|acento|color|fondo|barra|ancla|fija|pon|desancla|quita|saca|que |como |por que|para que|ayuda|estado|hay )/;
let results = [];
let selected = 0;

function searchItems(q) {
  const s = norm(q);
  if (!s) {
    const mode = comp.theme?.mode === "light" ? "oscuro" : "claro";
    return [
      { icon: "sparkle", label: "¿Qué pasa en mi equipo?", sub: "Hélix te lo cuenta", stay: true, run: () => respond("¿qué pasa?") },
      { icon: "note", label: "Nueva nota", sub: "Notas", run: () => openApp("notes", undefined, { folder: ["Documentos"] }) },
      { icon: "folder", label: "Abrir Archivos", sub: "Tus documentos", run: () => openApp("files") },
      { icon: "gear", label: `Modo ${mode}`, sub: "Te lo propongo y decides tú", stay: true, run: () => respond(`modo ${mode}`) },
      { icon: "shield", label: "Seguridad", sub: "Cómo te protege el sistema inmune", run: () => openApp("security") },
    ];
  }
  const apps = Object.keys(APPS).filter((id) => norm(APPS[id].name).includes(s) || APPS[id].aliases.some((a) => norm(a).includes(s)))
    .map((id) => ({ icon: APPS[id].icon, label: APPS[id].name, sub: "App", run: () => openApp(id) }));
  // F1: with real files, those of the person's home (they come a moment later).
  const files = (realFiles() ? findSoon(q, refreshSearch) : vfs.find(q)).slice(0, 5).map((f) => ({
    icon: f.folder ? "folder" : "file", label: f.name, sub: f.path.slice(0, -1).join(" › ") || "Inicio",
    run: () => (f.folder ? openApp("files", undefined, { path: f.path }) : realFiles() ? openPath(sys, f.path, f.kind)
      : openApp("notes", undefined, { path: f.path })) }));
  const ask = { icon: "sparkle", label: `Pedírselo a Hélix: «${q.trim()}»`, sub: "Intro", stay: true, agent: true, run: () => respond(q) };
  return COMMAND.test(s + " ") ? [ask, ...apps, ...files] : [...apps, ...files, ask];
}

function renderResults() {
  $("search-results").replaceChildren(...results.map((r, i) => el("button", {
    class: "result" + (i === selected ? " on" : "") + (r.agent ? " agent" : ""), type: "button", role: "option", "aria-selected": String(i === selected),
    on: { mousemove: () => { if (selected !== i) { selected = i; renderResults(); } }, click: () => run(i) } },
    el("span", { class: "result-icon" }, icon(r.icon, 18)),
    el("span", { class: "result-text" }, el("span", { text: r.label }), el("span", { class: "muted", text: r.sub })))));
}

function refreshSearch() {
  results = searchItems($("search-input").value);
  selected = 0;
  renderResults();
}

/** Hélix's answer, or its proposal, in place of the results. */
function showInSearch(node) {
  $("search-results").replaceChildren(el("div", { class: "search-answer" }, node,
    el("button", { class: "link", type: "button", text: "← Volver", on: { click: () => { refreshSearch(); $("search-input").focus(); } } })));
}

function respond(q) {
  const r = understand(q);
  if (r) { openSearch(); showInSearch(r); }
}

function run(i) {
  const r = results[i];
  if (!r) return;
  if (!r.stay) closeSearch();
  r.run();
}

function openSearch() {
  $("search-panel").hidden = false;
  document.body.classList.add("searching");
}

function closeSearch() {
  $("search-panel").hidden = true;
  document.body.classList.remove("searching");
  $("search-input").value = "";
  $("search-input").blur();
}

/** Locks the desktop (the server does: session.js); without a password, says where to set one. */
async function lock() {
  closeStart();
  if (!(await lockNow(comp?.user))) {
    notify({ title: "Bloquear", text: "Para bloquear el escritorio, elige antes una contraseña en Ajustes › Bloqueo.",
      actions: [["Abrir Ajustes", () => openApp("settings", undefined, { page: "lock" })]], quiet: true });
  }
}

// N14.4: unlocking loads the page again (session.js: everything comes from the server again), and
// the windows the person had open went with it (seen on 2026-12-10). When the person locks, the
// windows open then (which app, where, whether minimized) are kept in the page's sessionStorage,
// which outlives the reload, under the person's name; and opened again once, by them only.
const OPEN_KEY = "helix-open-at-lock";

function keepOpenForUnlock() {
  const open = [...windows.entries()].map(([app, { win }]) => ({
    app,
    x: parseFloat(win.style.left) || 0,
    y: parseFloat(win.style.top) || 0,
    w: parseFloat(win.style.width) || 680,
    h: parseFloat(win.style.height) || 460,
    minimized: win.classList.contains("minimized"),
  }));
  try {
    sessionStorage.setItem(OPEN_KEY, JSON.stringify({ user: comp?.user || "", open }));
  } catch { /* no storage: the windows are not kept */ }
}

function reopenAfterLock() {
  let kept = null;
  try {
    kept = JSON.parse(sessionStorage.getItem(OPEN_KEY) || "null");
    sessionStorage.removeItem(OPEN_KEY);
  } catch { return; }
  if (!kept || kept.user !== (comp?.user || "") || !Array.isArray(kept.open)) return;
  for (const o of kept.open) {
    if (!APPS[o.app] || windows.has(o.app)) continue;
    openApp(o.app, { x: o.x, y: o.y, w: o.w, h: o.h });
    if (o.minimized) windows.get(o.app)?.win.classList.add("minimized");
  }
  renderTaskbar();
}

/** Alt+Tab: the next window (Shift+Alt+Tab, the one before), brought back if minimized. */
function cycleWindows(back) {
  const ids = [...windows.keys()];
  if (!ids.length) return;
  const now = ids.findIndex((id) => windows.get(id).win.classList.contains("focused"));
  const next = ids[(now + (back ? -1 : 1) + ids.length) % ids.length];
  const w = windows.get(next);
  w.win.classList.remove("minimized");
  focus(next);
  (w.win.querySelector(".body input, .body textarea, .body button, .body select") || w.win.querySelector("button"))?.focus({ preventScroll: true });
}

// --- Start --------------------------------------------------------------------------------------------
// --- Power: power.js (ampliacion.md, S2: through E1's helix-launch) -----------------------------
const QUICK_NOTE = ["Documentos", "Nota rápida.txt"];

/** L1: ends the person's session, once they say so: everything of theirs ends, and the greeter
 *  comes back (helix-session). Only in a session of Hélix's own kernel. */
async function askLogout() {
  closeStart();
  closeSearch();
  const who = await sessionInfo();
  if (!who?.can_logout) {
    notify({ title: "Cerrar sesión", text: "Este escritorio corre fuera de un equipo Hélix: aquí no hay sesión que cerrar.", quiet: true });
    return;
  }
  const yes = el("button", { class: "btn primary", type: "button", text: "Cerrar sesión", on: { click: async () => {
    $("dialog").hidden = true;
    await flush();
    if (!(await logout())) notify({ title: "Cerrar sesión", text: "No he podido pedírselo al equipo." });
  } } });
  $("dialog").replaceChildren(el("div", { class: "dialog-box", role: "dialog", "aria-label": "Cerrar sesión" },
    el("h2", { text: "¿Cerrar sesión?" }),
    el("p", { text: `Se cierra todo lo que tienes abierto${who.full ? `, ${who.full}` : ""}, y vuelve la pantalla de entrada.` }),
    el("div", { class: "row" },
      el("button", { class: "btn", type: "button", text: "Cancelar", on: { click: () => { $("dialog").hidden = true; } } }),
      yes)));
  $("dialog").hidden = false;
  yes.focus();
}

async function main() {
  // Locked: the lock screen, and nothing else (the server would not give it anyway).
  if (await startLocked()) return;
  // ampliacion.md, Z1: these do not wait for one another, and under emulation each answer took
  // seconds: they are asked at once.
  [, , , , comp] = await Promise.all([
    initVfs(), // the desktop's files, from this machine's disk
    initFiles(), // F1: or the person's own, when the server has them
    initTerminal(), // T1: and the person's shell
    loadNotifications(),
    getJSON("/composition"),
  ]);
  render();
  for (const o of comp.open || []) if (APPS[o.app]) openApp(o.app, o);
  reopenAfterLock();
  $("start-button").append(icon("helix", 22, "Inicio"));
  $("start-button").addEventListener("click", () => ($("start").hidden ? openStart() : closeStart()));
  $("search-glyph").append(icon("sparkle", 18));
  const input = $("search-input");
  input.addEventListener("focus", () => { openSearch(); refreshSearch(); });
  input.addEventListener("input", refreshSearch);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      selected = (selected + (e.key === "ArrowDown" ? 1 : -1) + results.length) % Math.max(results.length, 1);
      renderResults();
    } else if (e.key === "Enter") {
      e.preventDefault();
      run(selected);
    } else if (e.key === "Escape") closeSearch();
  });
  $("dock-core").setAttribute("data-label", "Núcleo inmune");
  $("start-button").setAttribute("data-label", "Todas las apps");
  for (const id of ["w-core", "dock-core"]) $(id).addEventListener("click", () => openApp("security"));
  const note = $("w-note");
  note.value = vfs.read(QUICK_NOTE) || "";
  note.addEventListener("input", () => vfs.write(QUICK_NOTE, note.value));
  // ampliacion.md, R2 and S2: the network's and the volume's indicators.
  initNetwork(() => { closeStart(); openApp("settings", undefined, { page: "network" }); });
  initSound(el);
  $("tray-bell").prepend(icon("bell", 18));
  $("tray-shield").addEventListener("click", () => openApp("security"));
  $("tray-bell").addEventListener("click", () => { renderCenter(); $("center").hidden = !$("center").hidden; $("start").hidden = true; });
  $("center-clear").addEventListener("click", () => { notifications = []; saveNotifications(); renderCenter(); renderTray(); });
  $("center-read").addEventListener("click", () => { for (const n of notifications) n.read = true; saveNotifications(); renderCenter(); renderTray(); });
  $("center-dnd").addEventListener("change", (e) => { dnd = e.target.checked; saveNotifications(); renderTray(); });
  $("start-lock").append(icon("lock", 18));
  $("start-lock").addEventListener("click", () => lock());
  $("start-power").append(icon("power", 18));
  $("start-power").addEventListener("click", (e) => {
    e.stopPropagation();
    const menu = $("power-menu");
    menu.hidden = !menu.hidden;
  });
  initPower({ el, notify, closeStart });
  // L1: «Cerrar sesión» (on Hélix's own kernel) and «Bloquear», by S2's power.js where it is
  // there (addPowerItem); without it, «Cerrar sesión» goes first in this menu.
  sessionInfo().then(async (who) => {
    const items = [{ id: "lock", label: "Bloquear", icon: "lock", run: () => lock() }];
    if (who?.can_logout) items.unshift({ id: "logout", label: "Cerrar sesión", icon: "lock", run: askLogout });
    let power = null;
    try { power = await import("./power.js"); } catch { /* not here */ }
    for (const item of items) {
      if (power?.addPowerItem) power.addPowerItem(item);
      else if (item.id === "logout") $("power-menu").prepend(el("button", { class: "power-item", type: "button", on: { click: item.run } }, icon(item.icon, 16), el("span", { text: item.label })));
    }
  });
  $("start-input").addEventListener("input", (e) => filterStart(e.target.value));
  $("start-input").addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    // The same order as the search bar below (`searchItems`): what the agent knows as an order
    // («apagar», «modo claro») is the agent's; otherwise, if what was typed names an app of this
    // desktop, Enter opens it, which is the one the tiles below are already showing; and only
    // what is neither goes to the agent. Without this, typing an app's name here and pressing
    // Enter answered «todavía no entiendo eso» with the app in sight, and the start menu had no
    // way at all of opening an app from the keyboard (seen on 2026-12-07, building N14.7).
    const s = norm(e.target.value);
    const app = s && !COMMAND.test(s + " ")
      && Object.keys(APPS).find((id) => norm(APPS[id].name).includes(s) || APPS[id].aliases.some((a) => norm(a).includes(s)));
    if (app) {
      closeStart();
      openApp(app);
      return;
    }
    const r = understand(e.target.value);
    if (r) $("start-result").replaceChildren(r);
  });
  $("desktop-surface").addEventListener("contextmenu", (e) => {
    if (e.target.closest(".window")) return;
    e.preventDefault();
    const menu = $("menu");
    menu.replaceChildren(
      el("button", { type: "button", text: "Personalizar…", on: { click: () => { menu.hidden = true; openApp("settings", undefined, { page: "look" }); } } }),
      el("button", { type: "button", text: "Nueva nota", on: { click: () => { menu.hidden = true; openApp("notes", undefined, { folder: ["Documentos"] }); } } }),
      el("button", { type: "button", text: "Abrir Archivos", on: { click: () => { menu.hidden = true; openApp("files"); } } }),
      el("button", { type: "button", text: "¿Qué es esto?", on: { click: () => { menu.hidden = true; explain({ type: "immune" }); } } }));
    Object.assign(menu.style, { left: e.clientX + "px", top: e.clientY + "px" });
    menu.hidden = false;
  });
  document.addEventListener("click", (e) => {
    if (!e.target.closest("#menu")) $("menu").hidden = true;
    if (!$("start").hidden && !e.target.closest("#start") && !e.target.closest("#start-button")) closeStart();
    if (!$("search-panel").hidden && !e.target.closest("#search") && !e.target.closest("#dialog")) closeSearch();
    if (!$("center").hidden && !e.target.closest("#center") && !e.target.closest("#tray-bell")) $("center").hidden = true;
  });
  $("dialog").addEventListener("click", (e) => { if (e.target.id === "dialog") $("dialog").hidden = true; });
  // The keyboard (H6): Super opens the start menu, Super+L locks, Alt+Tab goes to the next
  // window, Ctrl+Alt+T opens the Terminal, Ctrl+K the search. WebKitGTK under Wayland does not
  // set metaKey while Super is held (only for GDK's Meta), and may name the key «Super» (seen in
  // L1's boots on Hélix, docs/ampliacion.md): the page keeps whether it is down itself.
  const isSuper = (e) => ["Meta", "OS", "Super"].includes(e.key) || ["MetaLeft", "MetaRight", "OSLeft", "OSRight"].includes(e.code);
  let superAlone = false;
  let superHeld = false;
  window.addEventListener("blur", () => { superAlone = superHeld = false; });
  // Super, and Super+L, before the window with the focus sees the key (a window may keep keys to
  // itself: the Terminal does, and Super+L in it was an «l»). The other keys come after, so that a
  // window can keep Ctrl+K and the like.
  document.addEventListener("keydown", (e) => {
    if (isSuper(e)) { superAlone = superHeld = true; return; }
    superAlone = false;
    if ((e.metaKey || superHeld) && e.key.toLowerCase() === "l") { e.preventDefault(); e.stopPropagation(); lock(); }
  }, { capture: true });
  document.addEventListener("keydown", (e) => {
    const key = e.key.toLowerCase();
    if (isSuper(e)) return;
    const meta = e.metaKey || superHeld;
    if (e.altKey && e.key === "Tab") { e.preventDefault(); closeSearch(); cycleWindows(e.shiftKey); return; }
    if (e.ctrlKey && e.altKey && key === "t") { e.preventDefault(); closeStart(); closeSearch(); openApp("terminal"); return; }
    if ((e.ctrlKey || meta) && key === "k") { e.preventDefault(); closeStart(); $("search-input").focus(); }
    if (e.key === "Escape") { closeStart(); closeSearch(); $("dialog").hidden = true; $("center").hidden = true; $("menu").hidden = true; }
  });
  document.addEventListener("keyup", (e) => {
    if (!isSuper(e)) return;
    superHeld = false;
    if (superAlone) { superAlone = false; closeSearch(); $("start").hidden ? openStart() : closeStart(); }
  });
  renderTray();
  setInterval(renderTray, 15000);
  watchUse(() => comp.user, async () => { keepOpenForUnlock(); await flush(); });
  initClock((title, text) => notify({ title, text, alert: true }));
  initTime();
  // For looking at the shell while working on it: ?open=files,settings opens those apps,
  // ?start opens the start menu.
  const params = new URLSearchParams(location.search);
  // ?open=files,settings:about opens those apps, the part after ":" being a page of the app.
  for (const item of (params.get("open") || "").split(",")) {
    const [id, page] = item.split(":");
    if (APPS[id]) openApp(id, undefined, page ? { page } : undefined);
  }
  // C1: the windows of programs (helix-display), in the taskbar and in Inicio.
  initWindows({ el, icon, notify, closeStart });
  await poll();
  // Hito I: the first boot's assistant, over the desktop, until it is done.
  await startSetup({
    el, icon,
    immune: () => ({ learning: watcher().learning, learned: learnedReport(), head: immuneHeadline(), summary: immuneSummary() }),
    named: async () => { comp = await getJSON("/composition"); render(); },
  });
  if (params.has("start")) openStart();
  if (params.has("search")) {
    $("search-input").focus();
    if (params.get("search")) { $("search-input").value = params.get("search"); refreshSearch(); }
  }
  // ampliacion.md, Z1: every 2 s while there is an immune system to watch or the Monitor is open;
  // without either nothing that it brings changes, and it asks every 10 s (each answer costs the
  // web process, its network process and the server some CPU, much of it under emulation).
  const next = () => setTimeout(async () => {
    try { await poll(); } finally { next(); }
  }, live.connected || windows.has("monitor") ? 2000 : 10000);
  next();
}

main();
