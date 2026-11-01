// Hélix shell prototype (the local profile's desktop, in a browser for now).
//
// The desktop is a declarative composition (ui/composition.json): theme, dock, the windows
// that open at start, the capabilities granted to each app. The agent turns a request into
// a proposed change to that composition, shown as before → after, and nothing changes until
// you approve it; every applied change is recorded and can be undone. Any window, process
// or alert can be asked "what is this and why is it here?". The immune system's state comes
// live from helix. Everything from the system or the audit log goes in as text, never HTML.

const $ = (id) => document.getElementById(id);

/** Builds an element: el("div", { class, text, title, on: { click } }, ...children). */
function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null) continue;
    if (k === "class") e.className = v;
    else if (k === "text") e.textContent = v;
    else if (k === "on") for (const [ev, fn] of Object.entries(v)) e.addEventListener(ev, fn);
    else e.setAttribute(k, v);
  }
  for (const kid of kids.flat()) if (kid !== null && kid !== undefined) e.append(kid);
  return e;
}

const LEVELS = { log: "registrar", watch: "vigilar", limit: "limitar", isolate: "aislar" };
const RANK = { log: 1, watch: 2, limit: 3, isolate: 4 };

// --- Apps: each says what it is for, who answers for it, and what it may touch -----------
const APPS = {
  immune: {
    name: "Sistema inmune", aliases: ["sistema inmune", "inmune", "helix", "seguridad"],
    purpose: "Ver qué decide el sistema inmune y por qué: lo que se aparta de lo propio, lo que la ley bloquea.",
    responsible: "Hélix (helix watch)", caps: ["leer: estado y auditoría de helix"], mount: mountImmune,
  },
  processes: {
    name: "Procesos", aliases: ["procesos", "tareas", "administrador"],
    purpose: "Nada oculto: todo lo que corre, para qué está y quién responde de ello.",
    responsible: "Hélix", caps: ["leer: lista de procesos"], mount: mountProcesses,
  },
  files: {
    name: "Archivos", aliases: ["archivos", "ficheros", "explorador", "documentos"],
    purpose: "Ver y abrir tus documentos.",
    responsible: "Hélix", caps: ["leer ~/Documentos"], needsGrant: true, mount: mountFiles,
  },
  terminal: {
    name: "Terminal", aliases: ["terminal", "consola", "shell"],
    purpose: "Órdenes de texto, con las mismas capacidades explícitas que cualquier app.",
    responsible: "tú", caps: ["ejecutar: órdenes que tú escribes"], mount: mountTerminal,
  },
  composition: {
    name: "Composición", aliases: ["composicion", "ajustes", "configuracion", "escritorio", "historial"],
    purpose: "El escritorio es este fichero: cámbialo y se recompone. Cada cambio queda en el historial y se puede deshacer.",
    responsible: "tú", caps: ["escribir: la composición del escritorio"], mount: mountComposition,
  },
};

let comp = null;               // the composition in force
let live = { connected: false };
const windows = new Map();     // app id -> { win, update }
let z = 10;
let notified = null;           // audit seqs already shown as notifications

// --- Composition: load, diff, propose, apply ---------------------------------------------
async function getJSON(url) { return (await fetch(url, { cache: "no-store" })).json(); }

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

function proposalCard(title, why, after, onDone) {
  const changes = diff(comp, after);
  if (!changes.length) return el("p", { text: "Eso ya es así: no cambia nada." });
  const box = el("div", { class: "proposal" },
    el("h3", { text: title }),
    el("p", { class: "muted", text: "Propuesta. No cambia nada hasta que la apruebes; luego se puede deshacer." }),
    el("div", { class: "diff" }, changes.map((c) => el("div", {},
      el("span", { text: c.path + ": " }),
      c.old !== undefined ? el("span", { class: "old", text: c.old }) : el("span", { class: "muted", text: "(nada)" }),
      el("span", { text: " → " }),
      c.new !== undefined ? el("span", { class: "new", text: c.new }) : el("span", { class: "muted", text: "(se quita)" })))));
  const row = el("div", { class: "row" },
    el("button", { class: "btn primary", type: "button", text: "Aplicar",
      on: { click: async () => { await apply(after, why); box.replaceWith(el("p", { text: "Hecho. Está en el historial de Composición." })); onDone?.(); } } }),
    el("button", { class: "btn", type: "button", text: "Descartar", on: { click: () => box.replaceWith(el("p", { class: "muted", text: "Descartado." })) } }));
  box.append(row);
  return box;
}

async function apply(after, why) {
  const r = await fetch("/composition", { method: "PUT", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ composition: after, who: "tú", why }) });
  if (!r.ok) throw new Error("no se pudo guardar la composición");
  comp = after;
  render();
}

function propose(title, why, change) {
  const after = structuredClone(comp);
  change(after);
  openAgent();
  $("agent-result").replaceChildren(proposalCard(title, why, after));
}

// --- Rendering the desktop from the composition -------------------------------------------
const HEX = /^#[0-9a-fA-F]{6}$/;

function render() {
  const root = document.documentElement;
  root.dataset.mode = comp.theme?.mode === "light" ? "light" : "dark";
  root.dataset.bar = comp.bar?.position === "top" ? "top" : "bottom";
  root.style.setProperty("--accent", HEX.test(comp.theme?.accent || "") ? comp.theme.accent : "#4fc3a1");
  $("comp-name").textContent = comp.name || "";
  renderDock();
  for (const w of windows.values()) w.update?.();
}

function renderDock() {
  const ids = (comp.dock || []).filter((id) => APPS[id]);
  $("dock-apps").replaceChildren(...ids.map((id) => el("button", {
    class: "dock-item" + (windows.has(id) ? " open" : ""), type: "button", text: APPS[id].name,
    title: APPS[id].purpose, on: { click: () => dockClick(id) } })));
}

function dockClick(id) {
  const w = windows.get(id);
  if (!w) return openApp(id);
  if (w.win.classList.contains("minimized") || !w.win.classList.contains("focused")) {
    w.win.classList.remove("minimized");
    focus(id);
  } else w.win.classList.add("minimized");
}

// --- Windows ---------------------------------------------------------------------------------
function focus(id) {
  for (const [k, w] of windows) w.win.classList.toggle("focused", k === id);
  const w = windows.get(id);
  if (w) w.win.style.zIndex = String(++z);
}

function granted(id) {
  const caps = APPS[id].caps;
  const have = comp.grants?.[id] || [];
  return caps.every((c) => have.includes(c));
}

function openApp(id, geom) {
  const app = APPS[id];
  if (!app) return;
  if (windows.has(id)) { windows.get(id).win.classList.remove("minimized"); return focus(id); }
  if (app.needsGrant && !granted(id)) {
    // Security by construction: nothing may touch anything unless you grant it.
    return propose(`${app.name} pide: ${app.caps.join(", ")}`, `conceder a ${app.name}: ${app.caps.join(", ")}`,
      (c) => { c.grants = { ...(c.grants || {}), [id]: [...app.caps] }; });
  }
  const area = $("windows").getBoundingClientRect();
  const g = geom || { x: 60 + windows.size * 28, y: 60 + windows.size * 24, w: 560, h: 380 };
  const body = el("div", { class: "body" });
  const win = el("section", { class: "window", "aria-label": app.name },
    el("div", { class: "titlebar" },
      el("h2", { text: app.name }),
      el("span", { class: "caps" }, app.caps.map((c) => el("span", { class: "cap", text: c }))),
      el("span", { class: "spacer" }),
      el("button", { type: "button", "aria-label": "¿Qué es esto?", title: "¿Qué es esto?", text: "?", on: { click: () => explain({ type: "app", id }) } }),
      el("button", { type: "button", "aria-label": "Minimizar", title: "Minimizar", text: "–", on: { click: () => { win.classList.add("minimized"); } } }),
      el("button", { type: "button", "aria-label": "Maximizar", title: "Maximizar", text: "□", on: { click: () => toggleMax(win, area) } }),
      el("button", { type: "button", "aria-label": "Cerrar", title: "Cerrar", text: "×", on: { click: () => closeApp(id) } })),
    body);
  Object.assign(win.style, { left: g.x + "px", top: g.y + "px", width: g.w + "px", height: g.h + "px" });
  win.addEventListener("pointerdown", () => focus(id));
  drag(win);
  $("windows").append(win);
  const update = app.mount(body);
  windows.set(id, { win, update });
  focus(id);
  update?.();
  renderDock();
}

function closeApp(id) {
  windows.get(id)?.win.remove();
  windows.delete(id);
  renderDock();
}

function toggleMax(win) {
  if (win.dataset.restore) {
    Object.assign(win.style, JSON.parse(win.dataset.restore));
    delete win.dataset.restore;
  } else {
    win.dataset.restore = JSON.stringify({ left: win.style.left, top: win.style.top, width: win.style.width, height: win.style.height });
    Object.assign(win.style, { left: "0px", top: "0px", width: "100%", height: "100%" });
  }
}

/** Drag by the title bar; let go at a side edge to fill that half, at the top to maximize. */
function drag(win) {
  const bar = win.querySelector(".titlebar");
  bar.addEventListener("dblclick", () => toggleMax(win));
  bar.addEventListener("pointerdown", (e) => {
    if (e.target.closest("button")) return;
    const area = $("windows").getBoundingClientRect();
    const start = { x: e.clientX, y: e.clientY, left: win.offsetLeft, top: win.offsetTop };
    bar.setPointerCapture(e.pointerId);
    const move = (m) => {
      const left = Math.min(Math.max(start.left + m.clientX - start.x, -win.offsetWidth + 80), area.width - 80);
      const top = Math.min(Math.max(start.top + m.clientY - start.y, 0), area.height - 40);
      Object.assign(win.style, { left: left + "px", top: top + "px" });
    };
    const up = (u) => {
      bar.removeEventListener("pointermove", move);
      bar.removeEventListener("pointerup", up);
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

function currentLayout() {
  return [...windows.entries()].map(([app, { win }]) => ({
    app, x: win.offsetLeft, y: win.offsetTop, w: win.offsetWidth, h: win.offsetHeight }));
}

// --- Explainer: "what is this and why is it here?" ----------------------------------------
function explain(subject) {
  const title = $("explain-title"), body = $("explain-body");
  const dl = (pairs) => el("dl", {}, pairs.flatMap(([k, v]) => [el("dt", { text: k }), el("dd", { text: v })]));
  if (subject.type === "app") {
    const app = APPS[subject.id];
    const why = windows.has(subject.id)
      ? ((comp.open || []).some((o) => o.app === subject.id) ? "Está en tu composición: se abre al empezar." : "La abriste tú.")
      : "Está en el dock de tu composición.";
    title.textContent = app.name;
    body.replaceChildren(dl([["Para qué", app.purpose], ["Responde", app.responsible],
      ["Puede", app.caps.join(", ") + (app.needsGrant ? (granted(subject.id) ? " (concedido por ti)" : " (sin conceder)") : "")],
      ["Por qué está aquí", why]]));
  } else if (subject.type === "entry") {
    const e = subject.entry;
    title.textContent = e.level ? `${e.program} (pid ${e.pid}) → ${LEVELS[e.level] || e.level}` : `Auditoría: ${e.kind}`;
    body.replaceChildren(dl([["Qué pasó", e.text], ["Cuándo", new Date(e.time_ms).toLocaleTimeString("es-ES")],
      ["Quién lo decidió", e.kind === "escalation" ? "el motor inmune (la IA solo endurece: nunca relaja una medida)"
        : e.text.includes("BLOCKED") ? "la ley, en el kernel, antes de que la llamada surtiera efecto" : "Hélix"],
      ["Y ahora", "Relajar una medida lo decide una persona y con un motivo, que queda en la auditoría: helix revert <pid> --why …"]]));
  } else if (subject.type === "process") {
    const last = (live.audit || []).filter((e) => e.pid === subject.pid).at(-1);
    title.textContent = `${subject.program} (pid ${subject.pid})`;
    body.replaceChildren(dl([["Nivel", LEVELS[subject.level] || subject.level],
      ["Por qué", last ? last.text : "No hay explicación en la parte de la auditoría que se muestra."],
      ["Lo vigila", "helix watch, en el cgroup vigilado"]]));
  } else {
    title.textContent = "Sistema inmune";
    body.replaceChildren(el("p", { text: immuneSummary() }));
  }
  $("explain").hidden = false;
  $("explain-close").focus();
}

// --- Live state and notifications -----------------------------------------------------------
function watcher() {
  const st = live.status;
  if (!live.connected) return { state: "sin conectar" };
  if (!st) return { state: "sin estado" };
  const running = live.now_ms - st.time_ms < 4000;
  const strong = (st.escalated || []).filter(([, , l]) => RANK[l] >= RANK.limit);
  return { state: running ? "en marcha" : "parado", running, strong, st };
}

function immuneSummary() {
  const w = watcher();
  if (!w.st) return `El sistema inmune está ${w.state}. Arranca la shell con --run lab/out/<pasada> para verlo en directo.`;
  const c = w.st.counters;
  const esc = Object.entries(c.escalations || {}).map(([l, n]) => `${n} a ${LEVELS[l] || l}`).join(", ") || "ninguna escalada";
  const now = w.strong.length ? `Ahora mismo hay ${w.strong.length} proceso(s) limitados o aislados.` : "Ahora mismo no hay nada limitado ni aislado.";
  return `El vigilante está ${w.state}: ${c.syscalls.toLocaleString("es-ES")} llamadas observadas, ${esc}, ` +
    `${c.policy_blocks} bloqueos del kernel y ${c.sensor_warnings} avisos del sensor. ${now}`;
}

function toast(entry) {
  const strong = RANK[entry.level] >= RANK.limit || entry.text.includes("BLOCKED");
  const t = el("div", { class: "toast" + (strong ? " alert" : "") },
    el("strong", { text: entry.level ? `helix · ${LEVELS[entry.level]}` : "helix · bloqueado en el kernel" }),
    el("p", { text: entry.text.length > 220 ? entry.text.slice(0, 220) + "…" : entry.text }),
    el("div", { class: "row" },
      el("button", { class: "btn", type: "button", text: "¿Qué es esto?", on: { click: () => explain({ type: "entry", entry }) } }),
      el("button", { class: "btn", type: "button", text: "Cerrar", on: { click: () => t.remove() } })));
  $("toasts").prepend(t);
  while ($("toasts").children.length > 3) $("toasts").lastChild.remove();
  setTimeout(() => t.remove(), 12000);
}

async function poll() {
  try { live = await getJSON("/state"); } catch { live = { connected: false }; }
  const w = watcher();
  const chip = $("immune-chip");
  chip.className = "chip" + (w.strong?.length ? " alert" : w.running ? " calm" : "");
  chip.textContent = w.strong?.length ? `inmune: ${w.strong.length} en alerta` : `inmune: ${w.running ? "en calma" : w.state}`;
  const entries = live.audit || [];
  if (notified === null) notified = new Set(entries.map((e) => e.seq)); // no flood of old news
  for (const e of entries) {
    if (notified.has(e.seq)) continue;
    notified.add(e.seq);
    if (RANK[e.level] >= RANK.watch || (e.kind === "policy" && e.text.includes("BLOCKED"))) toast(e);
  }
  for (const win of windows.values()) win.update?.();
}

// --- The apps ----------------------------------------------------------------------------------
function badge(level) { return el("span", { class: "badge " + (level || "other"), text: LEVELS[level] || level || "—" }); }

function mountImmune(body) {
  return () => {
    const w = watcher();
    if (!w.st) {
      body.replaceChildren(el("p", { text: immuneSummary() }),
        el("p", { class: "muted mono", text: "python ui/serve.py --run lab/out/gate-1b-wide" }));
      return;
    }
    const rows = (w.st.escalated || []).map(([pid, program, level]) => el("tr", {},
      el("td", { class: "mono", text: String(pid) }), el("td", { class: "mono", text: program }), el("td", {}, badge(level)),
      el("td", {}, el("button", { class: "link", type: "button", text: "¿por qué?", on: { click: () => explain({ type: "process", pid, program, level }) } }))));
    const decisions = (live.audit || []).filter((e) => e.kind === "escalation" || e.kind === "policy").slice(-25).reverse()
      .map((e) => el("tr", {},
        el("td", {}, e.level ? badge(e.level) : e.text.includes("BLOCKED")
          ? el("span", { class: "badge blocked", text: "bloqueado" }) : el("span", { class: "badge limit", text: "ley" })),
        el("td", { text: e.text.length > 140 ? e.text.slice(0, 140) + "…" : e.text }),
        el("td", {}, el("button", { class: "link", type: "button", text: "?", "aria-label": "¿Qué es esto?", on: { click: () => explain({ type: "entry", entry: e }) } }))));
    body.replaceChildren(
      el("p", { text: immuneSummary() }),
      el("h3", { text: "Procesos escalados ahora" }),
      rows.length ? el("table", {}, el("tbody", {}, rows)) : el("p", { class: "muted", text: "Ninguno: todo lo vigilado está en normal." }),
      el("h3", { text: "Últimas decisiones" }),
      decisions.length ? el("table", {}, el("tbody", {}, decisions)) : el("p", { class: "muted", text: "Todavía ninguna." }),
      el("p", { class: "muted", text: `Pasada: ${live.run} · ${live.entries} entradas de auditoría.` }));
  };
}

function mountProcesses(body) {
  return () => {
    const mine = [...windows.keys()].map((id) => el("tr", {},
      el("td", { text: APPS[id].name }), el("td", { class: "muted", text: APPS[id].purpose }), el("td", { text: APPS[id].responsible }),
      el("td", {}, el("button", { class: "link", type: "button", text: "?", "aria-label": "¿Qué es esto?", on: { click: () => explain({ type: "app", id }) } }))));
    const watched = (live.status?.escalated || []).map(([pid, program, level]) => el("tr", {},
      el("td", { class: "mono", text: `${program} (${pid})` }), el("td", {}, badge(level)),
      el("td", {}, el("button", { class: "link", type: "button", text: "?", on: { click: () => explain({ type: "process", pid, program, level }) } }))));
    body.replaceChildren(
      el("h3", { text: "En este escritorio" }),
      el("table", {}, el("thead", {}, el("tr", {}, ["App", "Para qué", "Responde", ""].map((h) => el("th", { text: h })))), el("tbody", {}, mine)),
      el("h3", { text: "Vigilados por helix (los escalados)" }),
      watched.length ? el("table", {}, el("tbody", {}, watched)) : el("p", { class: "muted", text: live.connected ? "Ninguno escalado." : "Sin conectar con helix." }),
      el("p", { class: "muted", text: "Todavía no muestra todos los procesos de la máquina: helix solo publica los escalados. Es lo siguiente que debe exponer." }));
  };
}

function mountFiles(body) {
  body.replaceChildren(
    el("p", { text: "Tiene concedido: leer ~/Documentos. Nada más." }),
    el("p", { class: "muted", text: "No está conectada al sistema de ficheros todavía. Cuando lo esté, solo verá lo que su capacidad permite, y cada apertura quedará en la auditoría." }),
    el("button", { class: "btn", type: "button", text: "Retirar el permiso", on: { click: () => propose("Retirar a Archivos: leer ~/Documentos", "retirar a Archivos su permiso", (c) => { delete c.grants.files; }) } }));
}

function mountTerminal(body) {
  const out = el("div", { class: "term", text: "hélix$ " });
  const input = el("input", { class: "mono", "aria-label": "Orden", placeholder: "escribe una orden y pulsa Intro", style: "width:100%; margin-top:8px; padding:8px; border-radius:8px; border:1px solid var(--line); background:var(--ground); color:var(--text)" });
  input.addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    out.textContent += input.value + "\nno conectada todavía: esta terminal tendrá capacidades explícitas, como cualquier app.\nhélix$ ";
    input.value = "";
  });
  body.replaceChildren(out, input);
}

function mountComposition(body) {
  const area = el("textarea", { "aria-label": "Composición (JSON)", spellcheck: "false" });
  const msg = el("p", { class: "muted" });
  const hist = el("div");
  const refresh = async () => {
    area.value = JSON.stringify(comp, null, 2);
    const h = await getJSON("/history");
    // Undoing is a change like any other: proposed, shown, approved, recorded.
    const undo = (e) => {
      openAgent();
      $("agent-result").replaceChildren(proposalCard(`Deshacer: ${e.why}`, `deshacer «${e.why}»`, e.before));
    };
    const row = (e) => el("tr", {},
      el("td", { class: "mono", text: new Date(e.time_ms).toLocaleTimeString("es-ES") }),
      el("td", { text: e.why || "(sin motivo)" }),
      el("td", { class: "muted", text: e.who }),
      el("td", {}, el("button", { class: "link", type: "button", text: "deshacer", on: { click: () => undo(e) } })));
    const newest = h.slice().reverse().slice(0, 30);
    hist.replaceChildren(newest.length
      ? el("table", {}, el("tbody", {}, newest.map(row)))
      : el("p", { class: "muted", text: "Sin cambios todavía." }));
  };
  body.replaceChildren(
    el("p", { class: "muted", text: "Este es tu escritorio, entero. Cámbialo y propón el cambio: verás qué cambia antes de aplicarlo." }),
    area,
    el("div", { class: "row" },
      el("button", { class: "btn primary", type: "button", text: "Proponer este cambio", on: { click: () => {
        try { const after = JSON.parse(area.value); openAgent(); $("agent-result").replaceChildren(proposalCard("Cambio a mano en la composición", "cambio a mano en la composición", after)); msg.textContent = ""; }
        catch (err) { msg.textContent = "No es JSON válido: " + err.message; } } } }),
      el("button", { class: "btn", type: "button", text: "Guardar la disposición de las ventanas", on: { click: () => propose("Guardar la disposición actual", "guardar la disposición de las ventanas", (c) => { c.open = currentLayout(); }) } })),
    msg, el("h3", { text: "Historial" }), hist);
  refresh();
  return () => { if (document.activeElement !== area) refresh(); };
}

// --- The agent: a request becomes an answer, an action, or a proposal you approve ------------
const COLORS = { verde: "#4fc3a1", azul: "#5aa9ff", naranja: "#f0a35e", morado: "#b48cff", rosa: "#ff8fc0", amarillo: "#e3c341", gris: "#9aa5b1", rojo: "#ff7272" };

function norm(s) { return s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/[¿?¡!.,]/g, "").trim(); }

function findApp(words) {
  const w = norm(words);
  return Object.keys(APPS).find((id) => APPS[id].aliases.some((a) => w.includes(norm(a))));
}

function answer(text) { return el("p", { text }); }

function understand(raw) {
  const s = norm(raw);
  let m;
  if (!s || s === "ayuda") return answer("Prueba: «abre terminal», «cierra procesos», «tema claro», «acento azul», «barra arriba», «pon terminal en el dock», «quita archivos del dock», «¿qué pasa?», «¿qué es procesos?».");
  if ((m = s.match(/^(abre|abrir|lanza|muestra|ensename)\s+(.+)$/)) && findApp(m[2])) {
    const id = findApp(m[2]); closeAgent(); openApp(id); return null; // opening changes nothing in the system
  }
  if ((m = s.match(/^(cierra|cerrar)\s+(.+)$/)) && findApp(m[2])) { closeApp(findApp(m[2])); return answer(`Cerrado: ${APPS[findApp(m[2])].name}.`); }
  if ((m = s.match(/^(tema|modo)\s+(oscuro|claro)$/))) {
    const mode = m[2] === "claro" ? "light" : "dark";
    return proposalCard(`Tema ${m[2]}`, `tema ${m[2]}`, Object.assign(structuredClone(comp), { theme: { ...comp.theme, mode } }));
  }
  if ((m = s.match(/^(acento|color)\s+(\S+)$/)) && (COLORS[m[2]] || HEX.test(m[2]))) {
    return proposalCard(`Acento ${m[2]}`, `acento ${m[2]}`, Object.assign(structuredClone(comp), { theme: { ...comp.theme, accent: COLORS[m[2]] || m[2] } }));
  }
  if ((m = s.match(/^barra\s+(arriba|abajo)$/))) {
    return proposalCard(`Barra ${m[1]}`, `barra ${m[1]}`, Object.assign(structuredClone(comp), { bar: { position: m[1] === "arriba" ? "top" : "bottom" } }));
  }
  if ((m = s.match(/^(pon|anade|agrega|fija)\s+(.+?)\s+(en el|al)\s+(dock|barra)$/)) && findApp(m[2])) {
    const id = findApp(m[2]);
    return proposalCard(`Fijar ${APPS[id].name} en el dock`, `fijar ${APPS[id].name} en el dock`,
      Object.assign(structuredClone(comp), { dock: [...new Set([...(comp.dock || []), id])] }));
  }
  if ((m = s.match(/^(quita|saca)\s+(.+?)\s+(del dock|de la barra)$/)) && findApp(m[2])) {
    const id = findApp(m[2]);
    return proposalCard(`Quitar ${APPS[id].name} del dock`, `quitar ${APPS[id].name} del dock`,
      Object.assign(structuredClone(comp), { dock: (comp.dock || []).filter((d) => d !== id) }));
  }
  if (/^(que pasa|estado|como va|como esta todo|hay algo raro)/.test(s)) return answer(immuneSummary());
  if ((m = s.match(/^(que es|para que sirve|por que esta)\s+(.+)$/)) && findApp(m[2])) { closeAgent(); explain({ type: "app", id: findApp(m[2]) }); return null; }
  return answer("Todavía no entiendo eso: este agente es de reglas, sin modelo. Con un modelo local entenderá lenguaje natural de verdad, y seguirá proponiéndote los cambios en vez de hacerlos. Escribe «ayuda» para ver qué sé hacer.");
}

function openAgent() { $("agent").hidden = false; $("agent-input").focus(); }
function closeAgent() { $("agent").hidden = true; $("agent-input").value = ""; $("agent-result").replaceChildren(); }

// --- Start ---------------------------------------------------------------------------------------
async function main() {
  comp = await getJSON("/composition");
  render();
  for (const o of comp.open || []) if (APPS[o.app]) openApp(o.app, o);
  $("agent-button").addEventListener("click", openAgent);
  $("immune-chip").addEventListener("click", () => (windows.has("immune") ? focus("immune") : openApp("immune")));
  $("agent-input").addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    const result = understand(e.target.value);
    if (result) $("agent-result").replaceChildren(result);
  });
  $("agent").addEventListener("click", (e) => { if (e.target.id === "agent") closeAgent(); });
  $("explain").addEventListener("click", (e) => { if (e.target.id === "explain") $("explain").hidden = true; });
  $("explain-close").addEventListener("click", () => { $("explain").hidden = true; });
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); openAgent(); }
    if (e.key === "Escape") { closeAgent(); $("explain").hidden = true; }
  });
  const tick = () => { $("clock").textContent = new Date().toLocaleTimeString("es-ES", { hour: "2-digit", minute: "2-digit" }); };
  tick(); setInterval(tick, 10000);
  await poll(); setInterval(poll, 2000);
}

main();
