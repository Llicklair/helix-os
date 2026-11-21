// The shell's apps. Each says what it is for, who answers for it and what it may touch
// (its capabilities); `mount(body, sys, arg)` fills its window and may return an `update`
// that the shell calls when the composition or the live state changes.
import { mountFiles, mountNotes, mountTrash, realFiles } from "./files.js";
import { addAlarm, addTimer, cancelTimer, clockData, onClockChange, removeAlarm, toggleAlarm } from "./clock.js";
import { datetimePanel } from "./datetime.js";
import { icon } from "./icons.js";
import { installApp } from "./install.js";
import { networkPanel } from "./network.js";
import { mountPeople } from "./people.js";
import { accountLock, hasPassword, lockState, setPassword } from "./session.js";
import { soundControls } from "./sound.js";
import { aboutPage, bytes, stateWord } from "./system.js";
import { chooseSetup, setupState } from "./setup.js";
import { makeTerminal, mountTerminal, realTerminal } from "./terminal.js";
import { PLACES, vfs } from "./vfs.js";
import { viewerApp } from "./viewer.js";

const VERB = { read: "leer", write: "escribir en", connect: "conectarse al puerto", exec: "ejecutar" };
const RANK = { log: 1, watch: 2, limit: 3, isolate: 4 };
const DONE = { log: "lo he anotado", watch: "lo estoy vigilando de cerca", limit: "lo he frenado (menos CPU)", isolate: "lo he congelado; no he borrado nada" };

/** One audit entry as a sentence for a person, or null if it is not worth telling. */
export function plain(e) {
  const m = e.text.match(/^`([^`]+)` tried to (\w+) (.+?) — BLOCKED/);
  if (m) return `He impedido que ${m[1]} intentara ${VERB[m[2]] || m[2]} ${m[3]}.`;
  if (e.kind === "escalation" && e.level) {
    if (e.text.includes("inherits")) return `${e.program} (pid ${e.pid}) sigue la medida de su proceso padre.`;
    if (e.text.includes("no previous experience")) return `${e.program} es nuevo en este equipo: ${DONE[e.level]}.`;
    if (e.text.includes("already confirmed threat")) return `${e.program} repite una amenaza que ya conozco: ${DONE[e.level]}.`;
    return `${e.program} (pid ${e.pid}) se estaba saliendo de lo normal: ${DONE[e.level]}.`;
  }
  return null;
}

export function makeApps(sys) {
  const { el } = sys;
  const btn = (text, onClick, cls = "btn") => el("button", { class: cls, type: "button", text, on: { click: onClick } });
  const n = (x) => x.toLocaleString("es-ES");
  /** JSON from the shell server, or null when it is not there (a browser off a Hélix machine). */
  const fetchJSON = async (url) => { try { const r = await fetch(url, { cache: "no-store" }); return r.ok ? r.json() : null; } catch { return null; } };

  /** The first boot, while it learns: what it is doing and what comes next. */
  function firstBoot(l) {
    const step = l.done ? 2 : 1;
    const steps = [
      ["Mirar", `Observo qué hacen los servicios de este equipo, también cómo arrancan (${sys.clock(l.elapsed)} de ${sys.clock(l.secs)}).`],
      ["Aprender", "Con lo que he visto construyo lo propio: lo que es normal aquí y en ningún otro equipo."],
      ["Vigilar", "Desde entonces, lo que se salga de lo propio lo freno, y te explico por qué."],
    ];
    return el("div", {},
      el("h3", { text: "Primer arranque" }),
      el("ol", { class: "steps" }, steps.map(([name, text], i) =>
        el("li", { class: i + 1 < step ? "done" : i + 1 === step ? "now" : "" },
          el("span", { class: "n", text: String(i + 1) }), el("span", {}, el("strong", { text: name }), el("span", { class: "muted", text: " · " + text }))))),
      el("p", { class: "muted", text: "Las reglas del sistema no necesitan aprender: ya bloquean en el kernel lo que nunca debe pasar, como leer las contraseñas del sistema." }));
  }

  /** What the first boot learned, in a few lines. */
  function ownSelf() {
    const r = sys.learnedReport();
    if (!r) return [];
    const when = new Date(r.time_ms).toLocaleString("es-ES", { day: "numeric", month: "long", hour: "2-digit", minute: "2-digit" });
    return [el("h3", { text: "Lo propio de este equipo" }),
      el("p", { class: "muted", text: `Lo aprendí el ${when}${r.traces ? `, de ${n(r.traces)} trazas` : ""}${r.lineages !== null ? `; ${r.lineages} linajes (quién lanza a quién)` : ""}.` }),
      el("div", { class: "chips" }, r.programs.map((p) => el("span", { class: "stat" }, el("b", { text: p.name }), el("span", { text: `${n(p.traces)} trazas · ${n(p.syscalls)} llamadas` }))))];
  }

  return {
    security: {
      name: "Seguridad", icon: "shield", aliases: ["seguridad", "sistema inmune", "inmune", "helix", "proteccion"],
      purpose: "Ver cómo te protege el sistema inmune: qué se ha salido de lo normal, qué ha bloqueado la ley y por qué.",
      responsible: "Hélix (helix watch)", caps: ["leer: estado del sistema inmune"],
      mount(body) {
        let drawn = "";
        return () => {
          const w = sys.watcher();
          const learning = w.learning;
          const now = `${sys.live.entries}|${w.running}|${JSON.stringify(sys.live.status?.escalated || [])}|${sys.comp().theme.mode}`
            + `|${learning ? Math.floor(learning.elapsed) + String(learning.done) : ""}|${sys.live.learned?.time_ms || ""}`;
          if (now === drawn) return;
          drawn = now;
          const alert = w.running && w.strong?.length > 0; // a stopped watcher is off, not alarmed
          const mood = alert ? " alert" : w.running ? "" : learning ? " learn" : " off";
          const head = el("div", { class: "hero" + mood },
            el("span", { class: "core" + mood, "aria-hidden": "true" }),
            el("div", {},
              el("h2", { text: sys.immuneHeadline() }),
              el("p", { text: sys.immuneSummary() })));
          if (learning) return body.replaceChildren(head, firstBoot(learning));
          // What matters (watch and above, and what the law blocked) one by one; the minor
          // notes, which a person does not need one at a time, in a single line.
          const told = (sys.live.audit || []).map((e) => ({ e, text: plain(e) })).filter((x) => x.text);
          const important = told.filter(({ e }) => !e.level || RANK[e.level] >= RANK.watch).slice(-10).reverse();
          const minor = told.filter(({ e }) => e.level === "log");
          const item = ({ e, text }) => el("li", {}, sys.badge(e.level || "blocked"), el("span", { text }),
            btn("¿Por qué?", () => sys.explain({ type: "entry", entry: e }), "link"));
          const names = [...new Set(minor.map(({ e }) => (e.program === "?" ? "desconocido" : e.program)))];
          const list = el("ul", { class: "events" }, important.map(item),
            minor.length ? el("li", { class: "minor" }, sys.badge("log"), el("details", {},
              el("summary", { text: `${minor.length} cosas menores anotadas (${names.slice(0, 6).join(", ")}${names.length > 6 ? "…" : ""})` }),
              el("ul", { class: "events" }, minor.slice(-20).reverse().map(item)))) : null);
          if (!important.length && !minor.length) list.append(el("li", { class: "muted", text: "No ha pasado nada que contar." }));
          const tech = el("details", {}, el("summary", { text: "Detalles técnicos" }),
            el("table", {}, el("tbody", {}, (sys.live.status?.escalated || []).map(([pid, program, level]) =>
              el("tr", {}, el("td", { class: "mono", text: `${program} (${pid})` }), el("td", {}, sys.badge(level)))))),
            el("p", { class: "muted mono", text: sys.live.connected ? `${sys.live.run ? "pasada " + sys.live.run : "este equipo"} · ${sys.live.entries} entradas de auditoría` : "python ui/serve.py --run lab/out/<pasada>" }));
          body.replaceChildren(head, el("h3", { text: "Lo último que ha pasado" }), list, ...ownSelf(), tech);
        };
      },
    },

    files: {
      name: "Archivos", icon: "folder", aliases: ["archivos", "ficheros", "explorador", "documentos", "carpetas", "buscar archivos"],
      purpose: "Ver, abrir, organizar y buscar tus documentos.",
      responsible: "Hélix", caps: ["leer y escribir tus documentos"], needsGrant: true,
      mount(body, _sys, arg) {
        if (realFiles()) return mountFiles(body, sys, arg); // F1: the person's own files
        let path = arg?.path || ["Documentos"];
        let selected = null;
        let asking = null;   // the form of a rename, move or copy, while it is open
        let query = "";
        let inContent = false;
        const places = PLACES;
        const placeIcon = { Documentos: "file", Descargas: "download", Imágenes: "image", Música: "music", Papelera: "trash" };
        const open = (it, at) => {
          if (it.folder) { path = at; selected = null; query = ""; draw(); } else sys.openApp("notes", undefined, { path: at });
        };
        /** Every folder an entry could go to: not the Papelera, not inside itself. */
        const folders = (moving) => {
          const out = [];
          const walk = (p) => {
            if (moving && moving.every((part, i) => p[i] === part)) return;
            out.push(p);
            for (const e of vfs.list(p)) if (e.folder) walk([...p, e.name]);
          };
          for (const place of places) if (place !== "Papelera") walk([place]);
          return out;
        };
        const askRename = () => {
          const input = el("input", { class: "field", value: selected, "aria-label": "Nombre nuevo" });
          const done = () => {
            if (vfs.rename([...path, selected], input.value.trim())) { selected = input.value.trim(); asking = null; draw(); }
            else sys.notify?.({ title: "Renombrar", text: "Ese nombre no vale aquí, o ya hay algo que se llama así.", quiet: true });
          };
          input.addEventListener("keydown", (e) => { if (e.key === "Enter") done(); if (e.key === "Escape") { asking = null; draw(); } });
          asking = el("div", { class: "row ask" }, el("span", { text: "Nuevo nombre:" }), input, btn("Renombrar", done), btn("Cancelar", () => { asking = null; draw(); }));
          draw();
          input.focus({ preventScroll: true });
          input.select();
        };
        const askWhere = (copy) => {
          const from = [...path, selected];
          const choices = folders(copy ? null : from);
          const select = el("select", { class: "field", "aria-label": "Carpeta de destino" },
            choices.map((p, i) => el("option", { value: String(i), text: p.join(" › ") })));
          const done = () => {
            const to = choices[Number(select.value)];
            const ok = copy ? vfs.copy(from, to) : vfs.move(from, to);
            if (!ok) return sys.notify?.({ title: copy ? "Copiar" : "Mover", text: "Ahí ya hay algo con ese nombre, o no se puede.", quiet: true });
            asking = null;
            if (!copy) selected = null;
            draw();
          };
          asking = el("div", { class: "row ask" }, el("span", { text: copy ? "Copiar a:" : "Mover a:" }), select,
            btn(copy ? "Copiar" : "Mover", done), btn("Cancelar", () => { asking = null; draw(); }));
          draw();
          select.focus({ preventScroll: true });
        };
        const draw = () => {
          const inTrash = path[0] === "Papelera";
          const side = el("nav", { class: "side" }, places.map((p) => el("button", {
            class: "side-item" + (path[0] === p ? " on" : ""), type: "button", on: { click: () => { path = [p]; selected = null; asking = null; query = ""; draw(); } } },
            icon(placeIcon[p], 16), el("span", { text: p }))));
          const search = el("input", { class: "field search-files", type: "search", value: query, placeholder: "Buscar", "aria-label": "Buscar en tus archivos" });
          search.addEventListener("input", () => { query = search.value; drawItems(); });
          const content = el("label", { class: "check" }, el("input", { type: "checkbox", ...(inContent ? { checked: "" } : {}) }), " en el contenido");
          content.firstChild.addEventListener("change", (e) => { inContent = e.target.checked; drawItems(); });
          const origin = inTrash && selected ? vfs.origin(selected) : null;
          const crumbs = el("div", { class: "crumbs" },
            path.length > 1 ? el("button", { class: "icon-btn", type: "button", "aria-label": "Atrás", on: { click: () => { path = path.slice(0, -1); selected = null; draw(); } } }, icon("back", 16)) : null,
            el("span", { text: path.join(" › ") }), el("span", { class: "spacer" }), search, content);
          const actions = el("div", { class: "row actions" },
            !inTrash ? btn("Nueva carpeta", () => { let n = 1; while (!vfs.mkdir([...path, `Carpeta ${n}`]) && n < 50) n++; draw(); }) : null,
            !inTrash ? btn("Nueva nota", () => sys.openApp("notes", undefined, { folder: path })) : null,
            selected && !inTrash ? btn("Renombrar", askRename) : null,
            selected && !inTrash ? btn("Mover…", () => askWhere(false)) : null,
            selected && !inTrash ? btn("Copiar…", () => askWhere(true)) : null,
            selected && inTrash ? btn(`Restaurar${origin ? ` en ${origin.join(" › ")}` : ""}`, () => { vfs.restore(selected); selected = null; draw(); }) : null,
            selected ? btn(inTrash ? "Borrar del todo" : "Mover a la papelera", () => { vfs.remove([...path, selected]); selected = null; draw(); }) : null);
          const grid = el("div", { class: "grid" });
          const drawItems = () => {
            grid.classList.toggle("found-list", !!query.trim());
            if (query.trim()) {
              const found = vfs.find(query, { content: inContent });
              grid.replaceChildren(...(found.length ? found.map((f) => el("button", {
                class: "item found", type: "button", title: f.path.join(" › "), on: { click: () => open(f, f.path) } },
                icon(f.folder ? "folder" : "file", 24), el("span", { text: f.name }),
                el("span", { class: "muted", text: f.path.slice(0, -1).join(" › ") + (f.line ? ` · «${f.line.trim().slice(0, 50)}»` : "") })))
                : [el("p", { class: "muted", text: "Nada coincide." })]));
              return;
            }
            const items = vfs.list(path);
            grid.replaceChildren(...(items.length ? items.map((it) => el("button", {
              class: "item" + (selected === it.name ? " on" : ""), type: "button", title: it.name,
              on: {
                click: () => { selected = it.name; asking = null; draw(); },
                dblclick: () => open(it, [...path, it.name]),
                keydown: (e) => {
                  if (e.key === "Enter" && selected === it.name) { e.preventDefault(); open(it, [...path, it.name]); }
                  if (e.key === "F2" && !inTrash) { selected = it.name; askRename(); }
                  if (e.key === "Delete") { vfs.remove([...path, it.name]); selected = null; draw(); }
                },
              } }, icon(it.folder ? "folder" : "file", 34), el("span", { text: it.name })))
              : [el("p", { class: "muted", text: inTrash ? "La papelera está vacía." : "Esta carpeta está vacía." })]));
          };
          drawItems();
          const where = el("p", { class: "muted files-where", text: `Tus archivos se guardan ${vfs.where()}.` });
          body.replaceChildren(el("div", { class: "files" }, side, el("div", { class: "files-main" }, crumbs, actions, asking, grid, where)));
          if (selected) body.querySelector(".item.on")?.focus({ preventScroll: true });
        };
        draw();
        return draw;
      },
    },

    notes: {
      name: "Notas", icon: "note", aliases: ["notas", "nota", "editor", "texto", "bloc"],
      purpose: "Escribir y guardar notas de texto en tus documentos.",
      responsible: "Hélix", caps: ["escribir en tus documentos"],
      mount(body, _sys, arg) {
        if (realFiles()) return mountNotes(body, sys, arg); // F1
        let path = arg?.path || null;
        const folder = arg?.folder || ["Documentos"];
        const name = el("input", { class: "name", "aria-label": "Nombre de la nota", value: path ? path.at(-1) : "Nota nueva.txt" });
        const text = el("textarea", { class: "paper", "aria-label": "Texto de la nota", spellcheck: "true" });
        text.value = path ? vfs.read(path) ?? "" : "";
        const status = el("span", { class: "muted" });
        const save = () => {
          let file = name.value.trim() || "Nota nueva.txt";
          if (!file.includes(".")) file += ".txt";
          const target = [...(path ? path.slice(0, -1) : folder), file];
          if (vfs.write(target, text.value)) { path = target; status.textContent = `Guardada en ${target.slice(0, -1).join(" › ")}`; }
          else status.textContent = "No se pudo guardar.";
        };
        text.addEventListener("keydown", (e) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") { e.preventDefault(); save(); } });
        body.replaceChildren(el("div", { class: "toolbar" }, name, btn("Guardar", save, "btn primary"), status), text);
        setTimeout(() => text.focus(), 0);
      },
    },

    browser: {
      name: "Navegador", icon: "globe", aliases: ["navegador", "internet", "web", "browser"],
      native: "helix-web", // J1: Hélix's browser, where this machine has it (windows.js)
      purpose: "Navegar por la web, con cada página aislada.",
      responsible: "Hélix", caps: ["red: solo cuando tú lo pidas"],
      mount(body) {
        body.replaceChildren(
          el("div", { class: "toolbar" }, el("input", { class: "name", "aria-label": "Dirección", placeholder: "Escribe una dirección…", disabled: "" })),
          el("div", { class: "empty-state" }, icon("wifiOff", 48),
            el("h2", { text: "Sin conexión, a propósito" }),
            el("p", { text: "Hélix no se conecta a nada sin que se lo pidas. Este navegador aún no existe: cuando exista, cada web correrá aislada y te dirá qué datos quiere enviar antes de enviarlos." })));
      },
    },

    settings: {
      name: "Ajustes", icon: "gear", aliases: ["ajustes", "configuracion", "preferencias", "personalizar"],
      purpose: "Personalizar el escritorio y revisar los permisos de cada app.",
      responsible: "tú", caps: ["escribir: la composición del escritorio"],
      mount(body, _sys, arg) {
        let page = arg?.page || "look";
        // ampliacion.md, R2 and S2: Red, Sonido and Fecha y hora (network.js, sound.js, datetime.js);
        // U2: Personas (people.js).
        const pages = { look: "Personalización", network: "Red", sound: "Sonido", datetime: "Fecha y hora", time: "Teclado y hora",
          lock: "Bloqueo", people: "Personas", privacy: "Privacidad y permisos", agent: "Agente", advanced: "Avanzado", about: "Acerca de" };
        const set = (why, change) => { const c = structuredClone(sys.comp()); change(c); sys.applyDirect(c, why); };
        const draw = () => {
          const comp = sys.comp();
          const nav = el("nav", { class: "side" }, Object.entries(pages).map(([k, v]) => el("button", {
            class: "side-item" + (page === k ? " on" : ""), type: "button", text: v, on: { click: () => { page = k; draw(); } } })));
          const main = el("div", { class: "settings-main" });
          if (page === "look") {
            const choice = (label, options, current, onPick) => el("div", { class: "setting" }, el("h3", { text: label }),
              el("div", { class: "row" }, options.map(([value, text]) => el("button", {
                class: "btn" + (value === current ? " primary" : ""), type: "button", text, "aria-pressed": String(value === current), on: { click: () => onPick(value) } }))));
            // Hito I: the name the start menu and the lock show.
            const name = el("input", { class: "field", type: "text", maxlength: "40", "aria-label": "Tu nombre", value: comp.user || "" });
            const saveName = () => {
              const n = name.value.trim();
              if (n && n !== comp.user) set(`tu nombre: ${n}`, (c) => { c.user = n; });
            };
            name.addEventListener("keydown", (e) => { if (e.key === "Enter") saveName(); });
            main.append(
              el("div", { class: "setting" }, el("h3", { text: "Tu nombre" }), el("div", { class: "row" }, name, btn("Guardar", saveName))),
              choice("Modo", [["light", "Claro"], ["dark", "Oscuro"]], comp.theme.mode, (v) => set(`modo ${v === "light" ? "claro" : "oscuro"}`, (c) => { c.theme.mode = v; })),
              el("div", { class: "setting" }, el("h3", { text: "Color de acento" }), el("div", { class: "row" },
                Object.entries(sys.COLORS).map(([n, hex]) => el("button", {
                  class: "swatch" + (hex === comp.theme.accent ? " on" : ""), type: "button", title: n, "aria-label": `Acento ${n}`, style: `background:${hex}`,
                  on: { click: () => set(`acento ${n}`, (c) => { c.theme.accent = hex; }) } })))),
              el("div", { class: "setting" }, el("h3", { text: "Fondo de pantalla" }), el("div", { class: "row" },
                Object.entries(sys.WALLPAPERS).map(([k, label]) => el("button", {
                  class: "wall-thumb wall-" + k + (comp.theme.wallpaper === k ? " on" : ""), type: "button", "aria-label": `Fondo ${label}`, title: label,
                  on: { click: () => set(`fondo ${label}`, (c) => { c.theme.wallpaper = k; }) } }, el("span", { text: label }))))),
              choice("Barra de tareas", [["bottom", "Abajo"], ["top", "Arriba"]], comp.bar.position, (v) => set(`barra ${v === "top" ? "arriba" : "abajo"}`, (c) => { c.bar.position = v; })),
              choice("Efectos", [["light", "Ligeros (más fluido)"], ["full", "Completos (cristal y auroras en movimiento)"]], comp.theme.effects === "full" ? "full" : "light",
                (v) => set(`efectos ${v === "full" ? "completos" : "ligeros"}`, (c) => { c.theme.effects = v; })));
          } else if (page === "network") {
            main.append(el("div", { class: "setting" }, el("h3", { text: "Red" }), networkPanel(el)));
          } else if (page === "sound") {
            main.append(el("div", { class: "setting" }, el("h3", { text: "Volumen" }), soundControls(el),
              el("p", { class: "muted", text: "El volumen es el del servidor de sonido de este equipo: vale para todos los programas, y se guarda para ti." })));
          } else if (page === "datetime") {
            main.append(datetimePanel(el));
          } else if (page === "time") {
            // Hito I: the keyboard layout and the time zone, as the first boot's assistant asks
            // them; on a Hélix machine a root unit applies them and the desktop opens again.
            const box = el("div", {}, el("p", { class: "muted", text: "Leyendo el equipo…" }));
            const say = el("p", { class: "muted", role: "status" });
            const pick = async (body) => {
              const r = await chooseSetup(body);
              say.textContent = r.status !== 200 ? "No he podido hablar con el equipo."
                : r.data.applying ? "Lo aplico en el equipo: el escritorio se vuelve a abrir en unos segundos."
                  : "En este navegador no se aplica; en un equipo Hélix, sí.";
            };
            setupState().then((st) => {
              if (!st) return box.replaceChildren(el("p", { class: "muted", text: "No he podido hablar con el equipo." }));
              const keyboard = st.keyboard || st.applied.keyboard;
              const zone = el("select", { class: "field", "aria-label": "Zona horaria", on: { change: (e) => pick({ timezone: e.target.value }) } },
                st.zones.map(([id, label]) => el("option", { value: id, text: label })));
              zone.value = st.timezone || st.applied.timezone;
              box.replaceChildren(
                el("div", { class: "setting" }, el("h3", { text: "Teclado" }), el("div", { class: "row" }, st.layouts.map(([id, label]) => el("button", {
                  class: "btn" + (id === keyboard ? " primary" : ""), type: "button", text: label, "aria-pressed": String(id === keyboard),
                  on: { click: () => pick({ keyboard: id }).then(draw) } })))),
                el("div", { class: "setting" }, el("h3", { text: "Zona horaria" }), zone));
            });
            main.append(box, say);
          } else if (page === "people") {
            mountPeople(main, { el, btn }); // U2: people.js
          } else if (page === "lock" && accountLock()) {
            // L1: on Hélix's own kernel, the lock is the account's.
            main.append(el("div", { class: "setting" }, el("h3", { text: "Bloqueo" }),
              el("p", { text: "El escritorio se bloquea con la contraseña de tu cuenta, desde Inicio, con Super+L o tras 5 minutos sin usarlo. Se cambia en Personas." }),
              btn("Abrir Personas", () => { page = "people"; draw(); })));
          } else if (page === "lock") {
            const has = hasPassword();
            const say = el("p", { class: "muted", role: "status" });
            const current = has ? el("input", { class: "field", type: "password", autocomplete: "current-password", "aria-label": "Contraseña actual", placeholder: "Contraseña actual" }) : null;
            const fresh = el("input", { class: "field", type: "password", autocomplete: "new-password", "aria-label": "Contraseña nueva", placeholder: "Contraseña nueva (4 caracteres o más)" });
            const result = { ok: "Hecho.", wrong: "La contraseña actual no es esa.", short: "Tiene que tener 4 caracteres o más.", down: "No he podido hablar con el equipo." };
            const change = async (remove) => {
              const r = await setPassword(current?.value ?? null, remove ? null : fresh.value);
              if (r === "ok") draw();
              else say.textContent = result[r];
            };
            main.append(el("div", { class: "setting" }, el("h3", { text: "Contraseña del escritorio" }),
              el("p", { text: has
                ? "El escritorio tiene contraseña. Se bloquea desde el menú de inicio, con Super+L y tras 5 minutos sin usarlo; mientras está bloqueado, el equipo no da nada a nadie sin ella."
                : "Sin contraseña, el escritorio no se puede bloquear. Elige una: el equipo guarda solo una huella de ella (scrypt), nunca la contraseña." }),
              el("div", { class: "row" }, current, fresh,
                btn(has ? "Cambiar" : "Poner contraseña", () => change(false)),
                has ? btn("Quitar la contraseña", () => change(true)) : null),
              say));
            lockState().then((s) => { if (s.has_password !== has) draw(); });
          } else if (page === "privacy") {
            const grants = Object.entries(comp.grants || {}).filter(([, caps]) => caps?.length);
            main.append(
              el("div", { class: "setting" }, el("h3", { text: "Cero telemetría" }),
                el("p", { text: "Hélix no envía nada fuera de tu equipo. No hay interruptor para activarlo porque no existe el código que lo haría. Esta página, además, tiene prohibido por el navegador conectarse a ningún otro sitio." })),
              el("div", { class: "setting" }, el("h3", { text: "Permisos concedidos" }),
                grants.length ? el("ul", { class: "events" }, grants.map(([id, caps]) => el("li", {},
                  el("span", { text: `${sys.app(id)?.name || id}: ${caps.join(", ")}` }),
                  btn("Retirar", () => set(`retirar permisos a ${sys.app(id)?.name || id}`, (c) => { delete c.grants[id]; }))))) :
                el("p", { class: "muted", text: "Ninguna app tiene permisos especiales." })));
          } else if (page === "agent") {
            main.append(el("div", { class: "setting" }, el("h3", { text: "Cómo funciona el agente" }),
              el("p", { text: "Escribe en el buscador del menú de inicio lo que quieres. Lo que no cambia nada (abrir una app, preguntar qué pasa) lo hace al momento; lo que cambia tu sistema te lo propone, con lo que cambia, y espera a que lo apruebes." }),
              el("p", { class: "muted", text: "Hoy entiende reglas, no lenguaje natural: no hay modelo todavía. Cuando lo haya será local, en tu equipo, y no podrá conceder permisos ni enviar nada fuera." })));
          } else if (page === "advanced") {
            main.append(el("div", { class: "setting" }, el("h3", { text: "Tu escritorio es un fichero" }),
              el("p", { text: "Todo lo que ves sale de una composición declarativa. Puedes editarla a mano; cada cambio queda en el historial y se puede deshacer." }),
              el("div", { class: "row" }, btn("Abrir Composición", () => sys.openApp("composition")),
                btn("Restablecer el escritorio", async () => sys.proposeReplace("Restablecer el escritorio", "restablecer el escritorio", await sys.defaultComp())))));
          } else {
            // ampliacion.md, S2: on Hélix's own kernel too (system.js).
            main.append(aboutPage(el));
          }
          body.replaceChildren(el("div", { class: "settings" }, nav, main));
        };
        draw();
        return draw;
      },
    },

    monitor: {
      name: "Monitor", icon: "activity", aliases: ["monitor", "procesos", "tareas", "administrador de tareas"],
      purpose: "Nada oculto: qué está abierto o corriendo, para qué y quién responde de ello.",
      responsible: "Hélix", caps: ["leer: lista de procesos"],
      mount(body) {
        let procs = null;
        let asked = 0;
        const LEVEL = { watched: "watch", limited: "limit", quarantine: "isolate" };
        const WORD = { watched: "vigilado", limited: "limitado", quarantine: "aislado" };
        const draw = () => {
          if (Date.now() - asked > 1500) {
            asked = Date.now();
            // ampliacion.md, Z1: drawn when the answer comes, not only at the shell's next poll.
            fetchJSON("/processes").then((p) => { procs = p; if (body.isConnected) draw(); });
          }
          const machine = [];
          if (procs?.available) {
            const list = [...procs.processes].sort((a, b) => b.cpu - a.cpu || b.memory - a.memory);
            const cpu = list.reduce((t, p) => t + p.cpu, 0);
            const memory = list.reduce((t, p) => t + p.memory, 0);
            const watched = list.filter((p) => p.helix).length;
            machine.push(
              el("h3", { text: "En este equipo" }),
              el("p", { class: "muted", text: `${list.length} procesos · CPU ${cpu.toLocaleString("es-ES", { maximumFractionDigits: 1 })} % · memoria en uso ${bytes(memory)} de ${bytes(procs.memory_total)} · ${watched} bajo la vigilancia de Hélix` }),
              // ampliacion.md, S2: the own kernel does not count each process's CPU time yet.
              procs.own ? el("p", { class: "muted", text: "El núcleo de Hélix aún no cuenta el tiempo de CPU de cada proceso: sale a 0 %." }) : null,
              el("table", { class: "procs" },
                el("thead", {}, el("tr", {}, ["Programa", "PID", "Usuario", "Estado", "CPU", "Memoria", "Hélix"].map((h) => el("th", { text: h })))),
                el("tbody", {}, list.slice(0, 60).map((p) => el("tr", {},
                  el("td", { text: p.name }), el("td", { class: "mono num", text: String(p.pid) }), el("td", { class: "muted", text: p.user }),
                  el("td", { class: "muted", text: stateWord(p.state) }),
                  el("td", { class: "mono num", text: `${p.cpu.toLocaleString("es-ES", { maximumFractionDigits: 1 })} %` }),
                  el("td", { class: "mono num", text: bytes(p.memory) }),
                  el("td", {}, p.helix ? el("span", { class: "badge " + LEVEL[p.helix], text: WORD[p.helix] }) : null))))),
              list.length > 60 ? el("p", { class: "muted", text: `y ${list.length - 60} más, con menos CPU y memoria.` }) : null);
          }
          const open = sys.openIds().map((id) => el("tr", {},
            el("td", {}, el("span", { class: "with-icon" }, icon(sys.app(id).icon, 16), el("span", { text: sys.app(id).name }))),
            el("td", { class: "muted", text: sys.app(id).purpose }), el("td", { text: sys.app(id).responsible }),
            el("td", {}, btn("?", () => sys.explain({ type: "app", id }), "link"))));
          const watched = (sys.live.status?.escalated || []).map(([pid, program, level]) => el("tr", {},
            el("td", { class: "mono", text: `${program} (${pid})` }), el("td", {}, sys.badge(level)),
            el("td", {}, btn("¿Por qué?", () => sys.explain({ type: "process", pid, program, level }), "link"))));
          // replaceChildren, unlike el(), would write out a null: leave the missing parts out.
          body.replaceChildren(...[
            ...machine,
            el("h3", { text: "Abierto en tu escritorio" }),
            el("table", {}, el("tbody", {}, open)),
            el("h3", { text: "Lo que se ha salido de lo normal" }),
            watched.length ? el("table", {}, el("tbody", {}, watched)) : el("p", { class: "muted", text: sys.live.connected ? "Nada fuera de lo normal." : "El sistema inmune no está conectado." }),
            procs?.available ? null : el("p", { class: "muted", text: "Este escritorio corre en un navegador, fuera de un equipo Hélix: no hay procesos del equipo que listar." }),
          ].filter(Boolean));
        };
        return draw;
      },
    },

    calculator: {
      name: "Calculadora", icon: "calc", aliases: ["calculadora", "calcular", "cuentas"],
      purpose: "Sumar, restar, multiplicar y dividir.",
      responsible: "Hélix", caps: ["ninguno"],
      mount(body) {
        let expr = "";
        let shown = "0";
        // A small parser of its own: the page's CSP forbids eval, and it should.
        const evaluate = (s) => {
          if (s.startsWith("-")) s = "0" + s; // a negative number to start with
          const tokens = s.match(/\d+(?:[.,]\d+)?|[+\-×÷]/g) || [];
          const values = [];
          const ops = [];
          const rank = { "+": 1, "-": 1, "×": 2, "÷": 2 };
          const apply = () => {
            const b = values.pop(), a = values.pop(), op = ops.pop();
            if (a === undefined || b === undefined) throw new Error("incompleta");
            values.push(op === "+" ? a + b : op === "-" ? a - b : op === "×" ? a * b : a / b);
          };
          for (const t of tokens) {
            if (rank[t]) {
              while (ops.length && rank[ops.at(-1)] >= rank[t]) apply();
              ops.push(t);
            } else values.push(parseFloat(t.replace(",", ".")));
          }
          while (ops.length) apply();
          if (values.length !== 1 || !Number.isFinite(values[0])) throw new Error("no da un número");
          return values[0];
        };
        const press = (k) => {
          if (k === "C") { expr = ""; shown = "0"; }
          else if (k === "←") { expr = expr.slice(0, -1); shown = expr || "0"; }
          else if (k === "=") {
            try {
              const v = evaluate(expr);
              shown = v.toLocaleString("es-ES", { maximumFractionDigits: 10, useGrouping: false });
              expr = shown;
            } catch { shown = "Error"; expr = ""; }
          } else if (k === "%") {
            try { const v = evaluate(expr) / 100; expr = v.toLocaleString("es-ES", { maximumFractionDigits: 10, useGrouping: false }); shown = expr; } catch { shown = "Error"; expr = ""; }
          } else { expr += k; shown = expr; }
          draw();
        };
        const keys = ["C", "←", "%", "÷", "7", "8", "9", "×", "4", "5", "6", "-", "1", "2", "3", "+", "0", ",", "="];
        const display = el("output", { class: "calc-display", "aria-live": "polite" });
        const pad = el("div", { class: "calc-keys" }, keys.map((k) => el("button", {
          class: "calc-key" + (/[÷×\-+=]/.test(k) ? " op" : "") + (k === "0" ? " wide" : ""), type: "button", text: k, on: { click: () => press(k) } })));
        const root = el("div", { class: "calc", tabindex: "0" }, display, pad);
        root.addEventListener("keydown", (e) => {
          const map = { "*": "×", "/": "÷", Enter: "=", Backspace: "←", Escape: "C", ".": "," };
          const k = map[e.key] || e.key;
          if (keys.includes(k)) { e.preventDefault(); press(k); }
        });
        const draw = () => { display.textContent = shown; };
        body.replaceChildren(root);
        draw();
        setTimeout(() => root.focus(), 0);
        return null;
      },
    },

    calendar: {
      name: "Calendario", icon: "calendar", aliases: ["calendario", "agenda", "fecha", "dia"],
      purpose: "Ver el mes y apuntar lo de cada día.",
      responsible: "Hélix", caps: ["leer y escribir tus notas del calendario"],
      mount(body) {
        const today = new Date();
        let month = new Date(today.getFullYear(), today.getMonth(), 1);
        let picked = new Date(today.getFullYear(), today.getMonth(), today.getDate());
        const key = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
        const notePath = (d) => ["Documentos", "Calendario", `${key(d)}.txt`];
        const same = (a, b) => key(a) === key(b);
        const draw = () => {
          const title = month.toLocaleDateString("es-ES", { month: "long", year: "numeric" });
          const head = el("div", { class: "cal-head" },
            el("button", { class: "icon-btn", type: "button", "aria-label": "Mes anterior", on: { click: () => { month = new Date(month.getFullYear(), month.getMonth() - 1, 1); draw(); } } }, icon("back", 16)),
            el("h3", { text: title.charAt(0).toUpperCase() + title.slice(1) }),
            el("button", { class: "icon-btn flip", type: "button", "aria-label": "Mes siguiente", on: { click: () => { month = new Date(month.getFullYear(), month.getMonth() + 1, 1); draw(); } } }, icon("back", 16)),
            el("span", { class: "spacer" }),
            btn("Hoy", () => { month = new Date(today.getFullYear(), today.getMonth(), 1); picked = new Date(today.getFullYear(), today.getMonth(), today.getDate()); draw(); }));
          const offset = (month.getDay() + 6) % 7; // weeks start on Monday
          const days = new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate();
          const cells = [];
          for (let i = 0; i < offset; i++) cells.push(el("span", { class: "cal-day empty" }));
          for (let d = 1; d <= days; d++) {
            const date = new Date(month.getFullYear(), month.getMonth(), d);
            const noted = (vfs.read(notePath(date)) || "").trim() !== "";
            cells.push(el("button", {
              class: "cal-day" + (same(date, today) ? " today" : "") + (same(date, picked) ? " on" : "") + (noted ? " noted" : ""), type: "button",
              text: String(d), "aria-label": date.toLocaleDateString("es-ES", { weekday: "long", day: "numeric", month: "long" }),
              on: { click: () => { picked = date; draw(); } } }));
          }
          const grid = el("div", { class: "cal-grid" }, ["L", "M", "X", "J", "V", "S", "D"].map((w) => el("span", { class: "cal-week", text: w })), cells);
          const label = picked.toLocaleDateString("es-ES", { weekday: "long", day: "numeric", month: "long" });
          const note = el("textarea", { class: "cal-note", "aria-label": `Notas del ${label}`, placeholder: "Apunta algo para este día…" });
          note.value = vfs.read(notePath(picked)) || "";
          note.addEventListener("input", () => {
            vfs.mkdir(["Documentos", "Calendario"]);
            vfs.write(notePath(picked), note.value);
          });
          note.addEventListener("change", draw); // the day gets its dot when you leave it
          body.replaceChildren(el("div", { class: "cal" }, head, grid,
            el("h3", { text: label.charAt(0).toUpperCase() + label.slice(1) }), note));
        };
        draw();
        return null;
      },
    },

    clock: {
      name: "Reloj", icon: "clock", aliases: ["reloj", "alarma", "alarmas", "temporizador", "despertador", "hora"],
      purpose: "Alarmas y temporizadores que avisan aunque el Reloj esté cerrado.",
      responsible: "tú", caps: ["avisarte a una hora"],
      mount(body) {
        const time = el("input", { class: "field", type: "time", "aria-label": "Hora de la alarma", value: "07:30" });
        const alarmLabel = el("input", { class: "field", "aria-label": "Nombre de la alarma", placeholder: "Nombre (opcional)" });
        const minutes = el("input", { class: "field", type: "number", min: "0", max: "9999", value: "5", "aria-label": "Minutos" });
        const seconds = el("input", { class: "field", type: "number", min: "0", max: "59", value: "0", "aria-label": "Segundos" });
        const timerLabel = el("input", { class: "field", "aria-label": "Nombre del temporizador", placeholder: "Nombre (opcional)" });
        const left = (ms) => { const s = Math.max(0, Math.ceil(ms / 1000)); return `${Math.floor(s / 3600) ? Math.floor(s / 3600) + ":" : ""}${String(Math.floor(s % 3600 / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`; };
        const alarms = el("ul", { class: "events" });
        const timers = el("ul", { class: "events" });
        const now = el("div", { class: "clock-now" });
        const draw = () => {
          const d = clockData();
          now.textContent = new Date().toLocaleTimeString("es-ES");
          alarms.replaceChildren(...(d.alarms.length ? d.alarms.map((a) => el("li", {},
            el("strong", { text: a.time }), el("span", { text: a.label }), el("span", { class: "spacer" }),
            btn(a.on ? "Activada" : "Desactivada", () => toggleAlarm(a.id), a.on ? "btn primary" : "btn"),
            btn("Quitar", () => removeAlarm(a.id), "link"))) : [el("li", { class: "muted", text: "No hay alarmas." })]));
          timers.replaceChildren(...(d.timers.length ? d.timers.map((t) => el("li", {},
            el("strong", { text: left(t.ends_ms - Date.now()) }), el("span", { text: t.label }), el("span", { class: "spacer" }),
            btn("Cancelar", () => cancelTimer(t.id), "link"))) : [el("li", { class: "muted", text: "No hay temporizadores." })]));
        };
        onClockChange(() => { if (body.isConnected) draw(); });
        body.replaceChildren(el("div", { class: "clock-app" }, now,
          el("div", { class: "setting" }, el("h3", { text: "Alarmas" }), alarms,
            el("div", { class: "row" }, time, alarmLabel, btn("Añadir alarma", () => { if (addAlarm(time.value, alarmLabel.value)) alarmLabel.value = ""; }))),
          el("div", { class: "setting" }, el("h3", { text: "Temporizadores" }), timers,
            el("div", { class: "row" }, minutes, el("span", { text: "min" }), seconds, el("span", { text: "s" }), timerLabel,
              btn("Empezar", () => { if (addTimer(Number(minutes.value) * 60 + Number(seconds.value), timerLabel.value)) timerLabel.value = ""; })))));
        draw();
      },
    },

    terminal: {
      name: "Terminal", icon: "terminal", aliases: ["terminal", "consola", "shell"],
      // T1: with the server's --terminal, the person's own shell (terminal.js); without it, H2's.
      get purpose() {
        return realTerminal() ? "Tu intérprete de órdenes, en tu carpeta personal: lo que corre ahí lo hace como tú."
          : "Órdenes de texto sobre tus archivos y el equipo, con capacidades explícitas: no ejecuta programas.";
      },
      responsible: "tú",
      get caps() { return realTerminal() ? ["ejecutar programas como tú"] : ["leer y escribir tus documentos", "leer el estado del equipo"]; },
      mount(body) {
        if (realTerminal()) return mountTerminal(body, sys);
        const term = makeTerminal();
        const out = el("div", { class: "term", role: "log", "aria-live": "polite", text: "Escribe help para ver las órdenes.\n" + term.prompt() });
        const input = el("input", { class: "term-input", "aria-label": "Orden", placeholder: "escribe una orden y pulsa Intro", autocomplete: "off", spellcheck: "false" });
        const past = [];
        let back = 0;
        input.addEventListener("keydown", async (e) => {
          if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            back = Math.max(0, Math.min(past.length, back + (e.key === "ArrowUp" ? 1 : -1)));
            input.value = back ? past[past.length - back] : "";
            return;
          }
          if (e.key !== "Enter") return;
          const line = input.value;
          input.value = "";
          back = 0;
          if (line.trim()) past.push(line);
          out.textContent += line + "\n";
          const result = await term.run(line);
          if (result === null) out.textContent = "";
          else if (result) out.textContent += result + "\n";
          out.textContent += term.prompt();
          out.scrollTop = out.scrollHeight;
        });
        body.replaceChildren(out, input);
        setTimeout(() => input.focus(), 0);
      },
    },

    trash: {
      name: "Papelera", icon: "trash", aliases: ["papelera", "basura"],
      purpose: "Lo que borras espera aquí hasta que vacíes la papelera.",
      responsible: "tú", caps: ["escribir en tus documentos"],
      mount(body) {
        if (realFiles()) return mountTrash(body, sys); // F1: freedesktop.org's trash
        const draw = () => {
          const items = vfs.list(["Papelera"]);
          body.replaceChildren(
            el("div", { class: "toolbar" }, el("span", { text: items.length ? `${items.length} elemento(s)` : "La papelera está vacía." }), el("span", { class: "spacer" }),
              items.length ? btn("Vaciar la papelera", () => { for (const it of items) vfs.remove(["Papelera", it.name]); draw(); }) : null),
            el("ul", { class: "events" }, items.map((it) => el("li", {}, icon(it.folder ? "folder" : "file", 18), el("span", { text: it.name }),
              el("span", { class: "muted", text: vfs.origin(it.name) ? `de ${vfs.origin(it.name).join(" › ")}` : "" }),
              btn("Restaurar", () => { vfs.restore(it.name); draw(); }, "link")))));
        };
        draw();
        return draw;
      },
    },

    viewer: viewerApp(sys), // F1

    composition: {
      name: "Composición", icon: "sparkle", aliases: ["composicion", "historial", "fichero del escritorio"],
      purpose: "Tu escritorio entero en un fichero declarativo, con su historial: cada cambio se puede deshacer.",
      responsible: "tú", caps: ["escribir: la composición del escritorio"],
      mount(body) {
        const area = el("textarea", { class: "code", "aria-label": "Composición (JSON)", spellcheck: "false" });
        const msg = el("p", { class: "muted" });
        const hist = el("div");
        let shown = null;
        const refresh = async () => {
          const text = JSON.stringify(sys.comp(), null, 2);
          if (text === shown) return;
          shown = text;
          if (document.activeElement !== area) area.value = text;
          const h = await sys.history();
          const row = (e) => el("tr", {},
            el("td", { class: "mono", text: new Date(e.time_ms).toLocaleTimeString("es-ES") }),
            el("td", { text: e.why || "(sin motivo)" }), el("td", { class: "muted", text: e.who }),
            el("td", {}, btn("deshacer", () => sys.proposeReplace(`Deshacer: ${e.why}`, `deshacer «${e.why}»`, e.before), "link")));
          const newest = h.slice().reverse().slice(0, 30);
          hist.replaceChildren(newest.length ? el("table", {}, el("tbody", {}, newest.map(row))) : el("p", { class: "muted", text: "Sin cambios todavía." }));
        };
        body.replaceChildren(
          el("p", { class: "muted", text: "Cámbialo y propón el cambio: verás qué cambia antes de aplicarlo." }), area,
          el("div", { class: "row" },
            btn("Proponer este cambio", () => {
              try { sys.proposeReplace("Cambio a mano en la composición", "cambio a mano en la composición", JSON.parse(area.value)); msg.textContent = ""; }
              catch (err) { msg.textContent = "No es JSON válido: " + err.message; }
            }, "btn primary"),
            btn("Guardar la disposición de las ventanas", () => { const c = structuredClone(sys.comp()); c.open = sys.layout(); sys.proposeReplace("Guardar la disposición actual", "guardar la disposición de las ventanas", c); })),
          msg, el("h3", { text: "Historial" }), hist);
        refresh();
        return refresh;
      },
    },

    // docs/ampliacion.md, I1: «Instalar Hélix» (ui/install.js).
    install: installApp(sys),
  };
}
