// The shell's apps. Each says what it is for, who answers for it and what it may touch
// (its capabilities); `mount(body, sys, arg)` fills its window and may return an `update`
// that the shell calls when the composition or the live state changes.
import { icon } from "./icons.js";
import { vfs } from "./vfs.js";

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
      name: "Archivos", icon: "folder", aliases: ["archivos", "ficheros", "explorador", "documentos", "carpetas"],
      purpose: "Ver, abrir y organizar tus documentos.",
      responsible: "Hélix", caps: ["leer y escribir tus documentos"], needsGrant: true,
      mount(body, _sys, arg) {
        let path = arg?.path || ["Documentos"];
        let selected = null;
        const places = ["Documentos", "Descargas", "Imágenes", "Música", "Papelera"];
        const placeIcon = { Documentos: "file", Descargas: "download", Imágenes: "image", Música: "music", Papelera: "trash" };
        const draw = () => {
          const side = el("nav", { class: "side" }, places.map((p) => el("button", {
            class: "side-item" + (path[0] === p ? " on" : ""), type: "button", on: { click: () => { path = [p]; selected = null; draw(); } } },
            icon(placeIcon[p], 16), el("span", { text: p }))));
          const crumbs = el("div", { class: "crumbs" },
            path.length > 1 ? el("button", { class: "icon-btn", type: "button", "aria-label": "Atrás", on: { click: () => { path = path.slice(0, -1); draw(); } } }, icon("back", 16)) : null,
            el("span", { text: path.join(" › ") }), el("span", { class: "spacer" }),
            path[0] !== "Papelera" ? btn("Nueva carpeta", () => { let n = 1; while (!vfs.mkdir([...path, `Carpeta ${n}`]) && n < 50) n++; draw(); }) : null,
            path[0] !== "Papelera" ? btn("Nueva nota", () => sys.openApp("notes", undefined, { folder: path })) : null,
            selected ? btn(path[0] === "Papelera" ? "Borrar del todo" : "Mover a la papelera", () => { vfs.remove([...path, selected]); selected = null; draw(); }) : null);
          const items = vfs.list(path);
          const grid = el("div", { class: "grid" }, items.length ? items.map((it) => el("button", {
            class: "item" + (selected === it.name ? " on" : ""), type: "button", title: it.name,
            on: {
              click: () => { selected = it.name; draw(); },
              dblclick: () => {
                if (it.folder) { path = [...path, it.name]; selected = null; draw(); }
                else sys.openApp("notes", undefined, { path: [...path, it.name] });
              },
            } }, icon(it.folder ? "folder" : "file", 34), el("span", { text: it.name })))
            : [el("p", { class: "muted", text: "Esta carpeta está vacía." })]);
          body.replaceChildren(el("div", { class: "files" }, side, el("div", { class: "files-main" }, crumbs, grid)));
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
        const pages = { look: "Personalización", privacy: "Privacidad y permisos", agent: "Agente", advanced: "Avanzado", about: "Acerca de" };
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
            main.append(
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
            main.append(el("div", { class: "setting" }, el("div", { class: "about" }, icon("helix", 56),
              el("div", {}, el("h2", { text: "Hélix" }),
                el("p", { text: "Prototipo del escritorio del perfil local. Por debajo, hoy: el sistema inmune de la fase 1 sobre Linux." }),
                el("p", { class: "muted", text: "Libre, sin telemetría, y la IA asiste pero no gobierna." })))));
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
        return () => {
          const open = sys.openIds().map((id) => el("tr", {},
            el("td", {}, el("span", { class: "with-icon" }, icon(sys.app(id).icon, 16), el("span", { text: sys.app(id).name }))),
            el("td", { class: "muted", text: sys.app(id).purpose }), el("td", { text: sys.app(id).responsible }),
            el("td", {}, btn("?", () => sys.explain({ type: "app", id }), "link"))));
          const watched = (sys.live.status?.escalated || []).map(([pid, program, level]) => el("tr", {},
            el("td", { class: "mono", text: `${program} (${pid})` }), el("td", {}, sys.badge(level)),
            el("td", {}, btn("¿Por qué?", () => sys.explain({ type: "process", pid, program, level }), "link"))));
          body.replaceChildren(
            el("h3", { text: "Abierto en tu escritorio" }),
            el("table", {}, el("tbody", {}, open)),
            el("h3", { text: "Vigilado por el sistema inmune (lo que se ha salido de lo normal)" }),
            watched.length ? el("table", {}, el("tbody", {}, watched)) : el("p", { class: "muted", text: sys.live.connected ? "Nada fuera de lo normal." : "El sistema inmune no está conectado." }),
            el("p", { class: "muted", text: "Aún no lista todos los procesos del equipo: el sistema inmune solo publica los que han escalado." }));
        };
      },
    },

    terminal: {
      name: "Terminal", icon: "terminal", aliases: ["terminal", "consola", "shell"],
      purpose: "Órdenes de texto, con las mismas capacidades explícitas que cualquier app.",
      responsible: "tú", caps: ["ejecutar: órdenes que tú escribes"],
      mount(body) {
        const out = el("div", { class: "term", text: "hélix:~$ " });
        const input = el("input", { class: "term-input", "aria-label": "Orden", placeholder: "escribe una orden y pulsa Intro" });
        input.addEventListener("keydown", (e) => {
          if (e.key !== "Enter") return;
          out.textContent += `${input.value}\nno conectada todavía: esta terminal tendrá capacidades explícitas, como cualquier app.\nhélix:~$ `;
          input.value = "";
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
        const draw = () => {
          const items = vfs.list(["Papelera"]);
          body.replaceChildren(
            el("div", { class: "toolbar" }, el("span", { text: items.length ? `${items.length} elemento(s)` : "La papelera está vacía." }), el("span", { class: "spacer" }),
              items.length ? btn("Vaciar la papelera", () => { for (const it of items) vfs.remove(["Papelera", it.name]); draw(); }) : null),
            el("ul", { class: "events" }, items.map((it) => el("li", {}, icon(it.folder ? "folder" : "file", 18), el("span", { text: it.name }),
              btn("Restaurar", () => { vfs.restore(it.name); draw(); }, "link")))));
        };
        draw();
        return draw;
      },
    },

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
  };
}
