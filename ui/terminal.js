// The Terminal. With the shell server's --terminal (T1, docs/ampliacion.md), the person's own
// shell, at the end of this file. Without it (the prototype, Hélix Live), as in hito H2: commands
// of its own, over the desktop's files (the same ones Archivos shows) and over what the shell
// server says about the machine (/system, /processes, as Acerca de and Monitor); then it runs no
// program of the machine. Its output is text, never HTML.

import { icon } from "./icons.js";
import { PLACES, vfs } from "./vfs.js";
import { Terminal } from "./vt.js";
import { View } from "./vtview.js";

const HOME = ["Documentos"];

const fetchJSON = async (url) => { try { const r = await fetch(url, { cache: "no-store" }); return r.ok ? r.json() : null; } catch { return null; } };
const human = (b) => b >= 1e9 ? `${(b / 1e9).toFixed(1)}G` : b >= 1e6 ? `${Math.round(b / 1e6)}M` : `${Math.round(b / 1e3)}K`;

/** Splits a command line into words; "quoted words" stay whole. */
function words(line) {
  const out = [];
  const re = /"([^"]*)"|'([^']*)'|(\S+)/g;
  let m;
  while ((m = re.exec(line))) out.push(m[1] ?? m[2] ?? m[3]);
  return out;
}

export function makeTerminal() {
  let cwd = [...HOME];
  const show = (path) => "/" + path.join("/");
  /** A path as words: from / if it starts so, else from the current folder; . and .. work. */
  const resolve = (p) => {
    if (p === undefined || p === "~") return [...HOME];
    const parts = p.startsWith("/") ? [] : p.startsWith("~/") ? [...HOME] : [...cwd];
    for (const part of p.replace(/^~\//, "").split("/")) {
      if (!part || part === ".") continue;
      if (part === "..") parts.pop();
      else parts.push(part);
    }
    return parts;
  };
  const isFolder = (path) => path.length === 0 || vfs.isFolder(path);
  const list = (path) => path.length === 0 ? PLACES.map((name) => ({ name, folder: true })) : vfs.list(path);
  const walk = (path, out = []) => {
    for (const e of list(path)) {
      const here = [...path, e.name];
      out.push({ path: here, folder: e.folder });
      if (e.folder) walk(here, out);
    }
    return out;
  };
  const glob = (pattern) => new RegExp("^" + pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".") + "$", "i");

  const COMMANDS = {
    help: ["lista las órdenes", () => Object.entries(COMMANDS).map(([name, [what]]) => `${name.padEnd(7)} ${what}`).join("\n")],
    pwd: ["dice en qué carpeta estás", () => show(cwd)],
    ls: ["lista una carpeta", (a) => {
      const path = resolve(a[0]);
      if (!isFolder(path)) return vfs.exists(path) ? path.at(-1) : `ls: ${a[0]}: no existe`;
      return list(path).map((e) => e.name + (e.folder ? "/" : "")).join("\n");
    }],
    cd: ["cambia de carpeta", (a) => {
      const path = resolve(a[0]);
      if (!isFolder(path)) return `cd: ${a[0]}: no es una carpeta`;
      cwd = path;
      return "";
    }],
    cat: ["muestra ficheros", (a) => a.map((p) => {
      const text = vfs.read(resolve(p));
      return text === undefined ? `cat: ${p}: no es un fichero` : text;
    }).join("\n")],
    mkdir: ["crea carpetas", (a) => a.map((p) => vfs.mkdir(resolve(p)) ? null : `mkdir: ${p}: no se puede crear`).filter(Boolean).join("\n")],
    touch: ["crea ficheros vacíos", (a) => a.map((p) => {
      const path = resolve(p);
      if (vfs.exists(path)) return null;
      return vfs.write(path, "") ? null : `touch: ${p}: no se puede crear`;
    }).filter(Boolean).join("\n")],
    mv: ["mueve o renombra: mv origen destino", (a) => {
      if (a.length !== 2) return "uso: mv origen destino";
      const [from, to] = [resolve(a[0]), resolve(a[1])];
      if (!vfs.exists(from)) return `mv: ${a[0]}: no existe`;
      const ok = isFolder(to) && to.length ? vfs.move(from, to)
        : from.slice(0, -1).join("/") === to.slice(0, -1).join("/") ? vfs.rename(from, to.at(-1))
          : vfs.move(from, to.slice(0, -1), to.at(-1));
      return ok ? "" : `mv: no se puede mover ${a[0]} a ${a[1]}`;
    }],
    cp: ["copia: cp origen destino", (a) => {
      if (a.length !== 2) return "uso: cp origen destino";
      const [from, to] = [resolve(a[0]), resolve(a[1])];
      if (!vfs.exists(from)) return `cp: ${a[0]}: no existe`;
      const made = isFolder(to) && to.length ? vfs.copy(from, to) : vfs.copy(from, to.slice(0, -1), to.at(-1));
      return made ? "" : `cp: no se puede copiar ${a[0]} a ${a[1]}`;
    }],
    rm: ["manda a la Papelera", (a) => a.map((p) => vfs.remove(resolve(p)) ? null : `rm: ${p}: no se puede borrar`).filter(Boolean).join("\n")],
    find: ["busca por nombre: find [carpeta] [patrón]", (a) => {
      const [where, pattern] = a.length >= 2 ? [resolve(a[0]), a[1]] : a.length === 1 && a[0].includes("*") ? [cwd, a[0]] : [resolve(a[0]), "*"];
      if (!isFolder(where)) return `find: ${a[0]}: no es una carpeta`;
      const re = glob(pattern);
      return walk(where).filter((e) => re.test(e.path.at(-1))).map((e) => show(e.path)).join("\n");
    }],
    grep: ["busca texto en ficheros: grep texto [ruta]", (a) => {
      if (!a.length) return "uso: grep texto [ruta]";
      const q = a[0].toLowerCase();
      const where = resolve(a[1]);
      const files = isFolder(where) ? walk(where).filter((e) => !e.folder).map((e) => e.path) : [where];
      const out = [];
      for (const f of files) {
        const text = vfs.read(f);
        if (text === undefined) continue;
        for (const line of text.split("\n")) if (line.toLowerCase().includes(q)) out.push(`${show(f)}: ${line}`);
      }
      return out.join("\n");
    }],
    echo: ["escribe lo que le das", (a) => a.join(" ")],
    uname: ["el sistema y su núcleo", async (a) => {
      const s = await fetchJSON("/system");
      if (!s?.available) return "uname: fuera de un equipo Hélix no hay sistema que describir";
      return a[0] === "-a" ? `${s.system} · ${s.hostname} · núcleo ${s.kernel} · ${s.machine}` : `núcleo ${s.kernel} (${s.machine})`;
    }],
    uptime: ["cuánto lleva encendido", async () => {
      const s = await fetchJSON("/system");
      if (!s?.available) return "uptime: no hay equipo que medir";
      const t = Math.round(s.uptime_s);
      return `encendido desde hace ${Math.floor(t / 86400)} d ${Math.floor(t % 86400 / 3600)} h ${Math.floor(t % 3600 / 60)} min`;
    }],
    ps: ["los procesos del equipo", async () => {
      const p = await fetchJSON("/processes");
      if (!p?.available) return "ps: no hay procesos que listar";
      const rows = [...p.processes].sort((x, y) => y.cpu - x.cpu || x.pid - y.pid)
        .map((x) => `${String(x.pid).padStart(7)}  ${x.name.padEnd(16).slice(0, 16)} ${String(x.cpu).padStart(5)}%  ${human(x.memory).padStart(5)}  ${x.helix || ""}`);
      return ["    PID  NOMBRE            CPU   MEM  HÉLIX", ...rows].join("\n");
    }],
    free: ["la memoria", async () => {
      const s = await fetchJSON("/system");
      if (!s?.available) return "free: no hay memoria que medir";
      return `total ${human(s.memory_total)} · libre ${human(s.memory_available)} · en uso ${human(s.memory_total - s.memory_available)}`;
    }],
    clear: ["limpia la pantalla", () => null],
  };

  return {
    prompt: () => `hélix:${show(cwd)}$ `,
    /** Runs one line; gives its output (null clears the screen). */
    async run(line) {
      const [name, ...args] = words(line);
      if (!name) return "";
      const command = COMMANDS[name];
      if (!command) return `${name}: no existe esa orden (escribe help). Esta terminal no ejecuta programas del equipo.`;
      return command[1](args);
    },
  };
}

// --- T1 (docs/ampliacion.md): the real Terminal --------------------------------------------------
// When the shell server runs with --terminal, the Terminal is the person's own shell on a
// pseudoterminal (ui/serve_pty.py), drawn by Hélix's own emulator (ui/vt.js, ui/vtview.js), with
// tabs. One long poll for all the tabs of this page; each tab asks from the byte it got to, so a
// page loaded again finds the sessions still there and what they kept.

let ptyState = "test";   // "real", "denied" (a terminal, but not for this page: no key) or "test"
let ptyInfo = null;

/** Asks the server whether it has a terminal (the desktop calls it as it starts). */
export async function initTerminal() {
  try {
    const r = await fetch("/pty", { cache: "no-store" });
    if (r.ok) {
      ptyInfo = await r.json();
      ptyState = "real";
    } else if (r.status === 403) ptyState = "denied";
  } catch { /* no server: the commands of its own */ }
}

/** Whether the Terminal runs the person's shell (or would, with the session's key). */
export const realTerminal = () => ptyState !== "test";

async function call(method, url, body, signal) {
  try {
    const r = await fetch(url, method === "GET" ? { cache: "no-store", signal }
      : { method, headers: { "Content-Type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body), signal });
    return { ok: r.ok, status: r.status, data: await r.json().catch(() => ({})) };
  } catch (e) {
    return { ok: false, status: 0, aborted: e?.name === "AbortError", data: {} };
  }
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

function bytesOf(b64) {
  const s = atob(b64);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

export function mountTerminal(body, sys) {
  const { el } = sys;
  if (ptyState === "denied") {
    body.replaceChildren(el("div", { class: "empty-state" }, icon("lock", 48), el("h2", { text: "Sin la llave de la sesión" }),
      el("p", { text: "Este escritorio no se abrió con la llave de tu sesión, así que el equipo no le abre una terminal. Vuelve a entrar en tu sesión." })));
    return null;
  }
  const shellName = (ptyInfo?.shell || "sh").split("/").pop();
  const bar = el("div", { class: "vt-tabs", role: "tablist", "aria-label": "Pestañas" });
  const stage = el("div", { class: "vt-stage" });
  body.classList.add("vt-body");
  body.replaceChildren(el("div", { class: "vt-app" }, bar, stage));
  const tabs = [];
  let active = null;
  let closed = false;
  let polling = null;      // the poll in flight, to call it off when the tabs change
  let wakeUp = null;

  const wake = () => { polling?.abort(); wakeUp?.(); };
  const say = (text) => sys.notify({ title: "Terminal", text, quiet: true });

  function makeTab() {
    const tab = { id: null, offset: 0, decoder: new TextDecoder("utf-8"), title: shellName, ended: false, pending: "", sending: false, timer: null };
    tab.term = new Terminal(80, 24, {
      reply: (s) => input(tab, s),
      title: (s) => { tab.title = s || shellName; drawTabs(); },
      bell: () => { tab.view.root.classList.add("bell"); setTimeout(() => tab.view.root.classList.remove("bell"), 150); },
    });
    tab.view = new View(tab.term, { el, send: (s) => input(tab, s), resized: (c, r) => resize(tab, c, r), keys: appKey });
    tab.view.root.hidden = true;
    stage.append(tab.view.root);
    tabs.push(tab);
    return tab;
  }

  async function start(tab) {
    tab.ended = false;
    tab.offset = 0;
    tab.decoder = new TextDecoder("utf-8");
    const res = await call("POST", "/pty", { cols: tab.term.cols, rows: tab.term.rows });
    if (!res.ok) {
      tab.ended = true;
      tab.term.write(`\r\n\x1b[31m${res.status === 429 ? "Hay demasiadas terminales abiertas (8 como mucho)." : `No se ha podido abrir el intérprete (${res.data.error || res.status}).`}\x1b[0m\r\n`);
      tab.view.schedule();
      return;
    }
    tab.id = res.data.id;
    wake();
  }

  async function newTab() {
    const tab = makeTab();
    show(tab);
    await new Promise((done) => requestAnimationFrame(done));
    tab.view.fit();
    await start(tab);
  }

  function show(tab) {
    active = tab;
    for (const t of tabs) t.view.root.hidden = t !== tab;
    tab.unseen = false;
    drawTabs();
    requestAnimationFrame(() => { tab.view.fit(); tab.view.focus(); });
  }

  function closeTab(tab) {
    if (tab.id && !tab.ended) call("DELETE", `/pty/${tab.id}`);
    tab.view.root.remove();
    tabs.splice(tabs.indexOf(tab), 1);
    if (!tabs.length) {
      body.closest("section.window")?.querySelector(".ctl.close")?.click(); // the last one closes the window
      return;
    }
    if (active === tab) show(tabs[Math.max(0, tabs.length - 1)]);
    else drawTabs();
    wake();
  }

  function drawTabs() {
    bar.replaceChildren(...tabs.map((t, i) => el("div", { class: "vt-tab" + (t === active ? " on" : "") + (t.ended ? " ended" : "") + (t.unseen ? " unseen" : ""), role: "tab",
      "aria-selected": String(t === active), title: t.title },
    el("button", { class: "vt-tab-name", type: "button", text: `${i + 1} · ${t.title}${t.ended ? " (terminado)" : ""}`, on: { click: () => show(t) } }),
    el("button", { class: "vt-tab-close", type: "button", "aria-label": "Cerrar la pestaña", text: "×", on: { click: () => closeTab(t) } }))),
    el("button", { class: "vt-tab-new", type: "button", "aria-label": "Pestaña nueva", title: "Pestaña nueva (Ctrl+Mayús+T)", text: "+", on: { click: () => newTab() } }));
  }

  /** The app's own keys, before the shell's. */
  function appKey(e) {
    const k = e.key.toLowerCase();
    if (e.ctrlKey && e.shiftKey && k === "t") { newTab(); return true; }
    if (e.ctrlKey && e.shiftKey && k === "w") { if (active) closeTab(active); return true; }
    if (e.ctrlKey && !e.shiftKey && (e.key === "PageUp" || e.key === "PageDown") && tabs.length > 1) {
      const i = tabs.indexOf(active);
      show(tabs[(i + (e.key === "PageUp" ? -1 : 1) + tabs.length) % tabs.length]);
      return true;
    }
    return false;
  }

  /** What the person types (and what the terminal answers), to the shell in order, in batches. */
  function input(tab, text) {
    if (tab.ended) {
      if (text.includes("\r") && tab.id !== "starting") { tab.id = "starting"; start(tab); } // another shell in this tab
      return;
    }
    tab.pending += text;
    flush(tab);
  }

  async function flush(tab) {
    if (tab.sending || !tab.id) return;
    tab.sending = true;
    while (tab.pending && tab.id && !tab.ended) {
      const data = tab.pending;
      tab.pending = "";
      const res = await call("POST", `/pty/${tab.id}/input`, { data });
      if (!res.ok && res.status === 423) { tab.pending = data + tab.pending; await sleep(2000); }
    }
    tab.sending = false;
  }

  function resize(tab, cols, rows) {
    clearTimeout(tab.timer);
    tab.timer = setTimeout(() => { if (tab.id && !tab.ended) call("POST", `/pty/${tab.id}/resize`, { cols, rows }); }, 120);
  }

  function receive(tab, got) {
    if (got.gone) return ended(tab, null);
    if (got.lost) tab.decoder = new TextDecoder("utf-8");
    if (got.data) {
      tab.term.write(tab.decoder.decode(bytesOf(got.data), { stream: true }));
      if (tab === active) tab.view.schedule();
      else if (!tab.unseen) { tab.unseen = true; drawTabs(); }
    }
    if (typeof got.next === "number") tab.offset = got.next;
    if (got.ended) ended(tab, got.exit);
    return null;
  }

  function ended(tab, exit) {
    if (tab.ended) return;
    tab.ended = true;
    const how = exit?.signal ? ` por la señal ${exit.signal}` : exit && exit.code ? ` con el código ${exit.code}` : "";
    tab.term.write(`\r\n\x1b[2m[El intérprete terminó${how}. Pulsa Intro para abrir otro.]\x1b[0m\r\n`);
    tab.view.schedule();
    drawTabs();
  }

  async function loop() {
    while (!closed) {
      const live = tabs.filter((t) => t.id && t.id !== "starting" && !t.ended);
      if (!live.length) {
        await new Promise((done) => { wakeUp = done; });
        wakeUp = null;
        continue;
      }
      polling = new AbortController();
      const res = await call("POST", "/pty/poll", { sessions: Object.fromEntries(live.map((t) => [t.id, t.offset])) }, polling.signal);
      polling = null;
      if (closed) return;
      if (!res.ok) {
        if (!res.aborted) await sleep(res.status === 423 ? 3000 : 1000);
        continue;
      }
      for (const [id, got] of Object.entries(res.data.sessions || {})) {
        const tab = live.find((t) => t.id === id);
        if (tab) receive(tab, got);
      }
    }
  }

  // The window closed: its shells too (a page that is only loaded again keeps them).
  const win = body.closest("section.window");
  if (win?.parentElement) {
    const watch = new MutationObserver(() => {
      if (win.isConnected) return;
      watch.disconnect();
      closed = true;
      polling?.abort();
      wakeUp?.();
      for (const t of tabs) if (t.id && !t.ended) call("DELETE", `/pty/${t.id}`);
    });
    watch.observe(win.parentElement, { childList: true });
  }
  new ResizeObserver(() => { if (active) requestAnimationFrame(() => active.view.fit()); }).observe(stage);

  (async () => {
    drawTabs();
    const res = await call("GET", "/pty");
    const there = res.ok ? res.data.sessions.filter((s) => !s.ended) : [];
    if (!there.length) return newTab();
    for (const s of there) {
      const tab = makeTab();
      tab.id = s.id; // from its first byte that serve.py kept
    }
    show(tabs[tabs.length - 1]);
    wake();
    return null;
  })();
  loop();
  return null;
}
