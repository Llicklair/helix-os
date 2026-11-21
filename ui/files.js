// F1 (docs/ampliacion.md): the person's own files, through the shell server's /files (its
// ui/serve_files.py, with --home), for Archivos, Notas, the Papelera and the image viewer. When
// the server has no real files (the prototype, Hélix Live, N13's test), the apps keep the test
// files of vfs.js. Paths here are arrays of names from the home ([] is the home), as in vfs.js.
// What the server says goes in as text, never as HTML. D8: a USB stick's paths start with
// "/media" (["/media", name, ...]), and the side lists the sticks, each with «Expulsar».
import { icon } from "./icons.js";

let state = "test";   // "real": /files answers; "denied": it has files, but not for this page (no key); "test"
let info = null;      // what GET /files/info said: the home, the person, the usual folders

/** Asks the server whether it has the person's files (the desktop calls it as it starts). */
export async function initFiles() {
  try {
    const r = await fetch("/files/info", { cache: "no-store" });
    if (r.ok) {
      info = await r.json();
      state = "real";
    } else if (r.status === 403) state = "denied";
  } catch { /* no server: the test files */ }
}

/** Whether Archivos, Notas and the Papelera work on real files (or would, with the key). */
export const realFiles = () => state !== "test";

const join = (path) => path.join("/");
const q = (path) => encodeURIComponent(join(path));

async function call(method, url, body) {
  try {
    const r = await fetch(url, method === "GET" ? { cache: "no-store" }
      : { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
    return { ok: r.ok, status: r.status, data: await r.json().catch(() => ({})) };
  } catch {
    return { ok: false, status: 0, data: {} };
  }
}

export const files = {
  list: (path) => call("GET", `/files/list?path=${q(path)}`),
  read: (path) => call("GET", `/files/read?path=${q(path)}`),
  rawUrl: (path) => `/files/raw?path=${q(path)}`,
  write: (path, text, mode, expect) => call("POST", "/files/write", { path: join(path), text, mode, expect }),
  mkdir: (path, free) => call("POST", "/files/mkdir", { path: join(path), free }),
  rename: (path, name) => call("POST", "/files/rename", { path: join(path), name }),
  move: (path, to) => call("POST", "/files/move", { path: join(path), to: join(to) }),
  copy: (path, to) => call("POST", "/files/copy", { path: join(path), to: join(to) }),
  trash: (path) => call("POST", "/files/trash", { path: join(path) }),
  trashList: () => call("GET", "/files/trash"),
  restore: (name) => call("POST", "/files/restore", { name }),
  remove: (name) => call("POST", "/files/delete", { name }),
  empty: () => call("POST", "/files/empty", {}),
  folders: () => call("GET", "/files/folders?path="),
  find: (text, content) => call("GET", `/files/find?q=${encodeURIComponent(text)}&content=${content ? 1 : 0}`),
  media: () => call("GET", "/files/media"),
  eject: (name) => call("POST", "/files/eject", { name }),
};

// What each answer of the server means, for a person.
const SAY = {
  EACCES: "No tienes permiso para eso.", EPERM: "No tienes permiso para eso.", EROFS: "Ahí no se puede escribir.",
  ENOENT: "Eso ya no está ahí.", EEXIST: "Ahí ya hay algo con ese nombre.", ENOTEMPTY: "La carpeta no está vacía.",
  EXDEV: "Eso está en otro disco: no se puede mover ahí.", ENOSPC: "No queda espacio en el disco.", EDQUOT: "No queda espacio en el disco.",
  EFBIG: "Es demasiado grande para abrirlo aquí.", EISDIR: "Es una carpeta.", ENOTDIR: "Eso no es una carpeta.",
  outside: "Eso está fuera de tu carpeta personal.", "bad path": "Ese nombre no vale.", "bad name": "Ese nombre no vale.",
  place: "Las carpetas de siempre no se mueven, ni se renombran, ni van a la papelera.",
  trash: "Lo que está en la papelera se saca con «Restaurar».", "into itself": "Una carpeta no puede ir dentro de sí misma.",
  changed: "El fichero cambió en el disco desde que lo abriste.", "not text": "No es un fichero de texto.",
  key: "Este escritorio no tiene la llave de la sesión: no puede abrir tus ficheros.",
  "stick trash": "En una memoria no hay papelera.", "no eject": "Este equipo no puede expulsar memorias desde aquí.",
  EBUSY: "La memoria está en uso: cierra lo que tengas abierto en ella.", EIO: "La memoria no responde: ¿se ha quitado?",
};
export function why(res) {
  if (res.status === 423) return "El escritorio está bloqueado.";
  if (res.status === 0) return "No he podido hablar con el equipo.";
  return SAY[res.data?.error] || `No se ha podido (${res.data?.error || res.status}).`;
}

/** The usual folders: [{ key, name, path: [...] }]. */
const places = () => (info?.places || []).map((p) => ({ ...p, path: p.path.split("/") }));
const documents = () => places().find((p) => p.key === "documents")?.path || ["Documentos"];
const PLACE_ICON = { desktop: "folder", documents: "file", downloads: "download", pictures: "image", music: "music", videos: "folder" };
const KIND_ICON = { folder: "folder", image: "image", text: "note", other: "file" };
const isPlace = (path) => path.length === 0 || places().some((p) => join(p.path) === join(path));
const onStick = (path) => path[0] === "/media";
const label = (path) => (onStick(path) ? path.slice(1) : ["Carpeta personal", ...path]).join(" › ");

/** Opens a file of the home with what fits its kind: text in Notas, an image in the viewer; for
 *  anything else, a file of another kind is tried as text before saying there is nothing. */
export async function openPath(sys, path, kind) {
  if (kind === "folder") return sys.openApp("files", undefined, { path });
  if (kind === "image") return sys.openApp("viewer", undefined, { path });
  if (kind === "text") return sys.openApp("notes", undefined, { path });
  const res = await files.read(path);
  if (res.ok) return sys.openApp("notes", undefined, { path });
  sys.notify({ title: path.at(-1), text: res.status === 415 ? "No hay ningún programa para abrir esto." : why(res), quiet: true });
  return null;
}

let lastQuery = null;
let lastFound = [];
let findTimer = null;
/** For the search bar: what /files/find found for `text` (at once if it already has it; else
 *  nothing yet, and `then` once it comes). */
export function findSoon(text, then) {
  if (text === lastQuery) return lastFound;
  lastQuery = text;
  lastFound = [];
  clearTimeout(findTimer);
  findTimer = setTimeout(async () => {
    const res = await files.find(text, false);
    if (text !== lastQuery) return;
    lastFound = res.ok ? res.data.results.map((r) => ({ ...r, path: r.path.split("/") })) : [];
    then();
  }, 200);
  return [];
}

function denied(body, el) {
  body.replaceChildren(el("div", { class: "empty-state" }, icon("lock", 48),
    el("h2", { text: "Sin la llave de la sesión" }),
    el("p", { text: "Este escritorio no se abrió con la llave de tu sesión, así que el equipo no le da tus ficheros. Vuelve a entrar en tu sesión." })));
}

/** Archivos, over the real files. Choosing an entry only marks it and changes the buttons: the
 *  view is drawn again when the folder changes, so a double click lands where it began. */
export function mountFiles(body, sys, arg) {
  const { el } = sys;
  if (state === "denied") return denied(body, el);
  const btn = (text, onClick, cls = "btn") => el("button", { class: cls, type: "button", text, on: { click: onClick } });
  let path = arg?.path || documents();
  let inTrash = false;
  let selected = null;
  let asking = false;
  let query = "";
  let inContent = false;
  let hidden = false;
  let entries = [];
  let trashItems = [];
  let found = null;
  let problem = "";
  let loading = 0;
  let seen = "";
  let lastLoad = 0;
  let sticks = [];
  const say = (text) => sys.notify({ title: "Archivos", text, quiet: true });
  const sorted = (list) => [...list].sort((a, b) => (b.type === "folder") - (a.type === "folder") || a.name.localeCompare(b.name, "es"));
  const grid = el("div", { class: "grid" });
  const actions = el("div", { class: "row actions" });
  const askBox = el("div");
  const crumbs = el("div", { class: "crumbs" });
  const side = el("nav", { class: "side" });
  const where = el("p", { class: "muted files-where" });

  /** Reads the folder (or the trash) again, then draws it; on the shell's ticks (`quiet`), only
   *  if something changed on the disk. */
  async function load(quiet = false) {
    const mine = ++loading;
    lastLoad = Date.now();
    const res = inTrash ? await files.trashList() : await files.list(path);
    if (mine !== loading) return;
    const now = JSON.stringify([inTrash, path, res.status, res.data]);
    if (quiet && now === seen) return;
    seen = now;
    problem = res.ok ? "" : why(res);
    if (inTrash) trashItems = res.ok ? res.data.items : [];
    else entries = res.ok ? res.data.entries : [];
    if (selected && !(inTrash ? trashItems : entries).some((e) => e.name === selected)) selected = null;
    drawItems();
    drawActions();
  }
  const ask = (form) => { asking = !!form; askBox.replaceChildren(...(form ? [form] : [])); };
  const go = (to, trash = false) => {
    path = to;
    inTrash = trash;
    selected = null;
    query = "";
    found = null;
    ask(null);
    entries = [];
    trashItems = [];
    drawFrame();
    load();
  };
  const done = (res, after) => { if (!res.ok) say(why(res)); else after?.(res); load(); };
  const entry = (name) => (inTrash ? trashItems : entries).find((e) => e.name === name);
  const open = (e, at) => (e.type === "folder" ? go(at) : openPath(sys, at, e.kind));
  const select = (name) => {
    selected = name;
    ask(null);
    for (const b of grid.querySelectorAll(".item")) b.classList.toggle("on", b.title === name);
    drawActions();
  };

  const askRename = () => {
    const input = el("input", { class: "field", value: selected, "aria-label": "Nombre nuevo" });
    const finish = async () => {
      const name = input.value.trim();
      const res = await files.rename([...path, selected], name);
      if (!res.ok) return say(why(res));
      selected = name;
      ask(null);
      return load();
    };
    input.addEventListener("keydown", (e) => { if (e.key === "Enter") finish(); if (e.key === "Escape") ask(null); });
    ask(el("div", { class: "row ask" }, el("span", { text: "Nuevo nombre:" }), input, btn("Renombrar", finish), btn("Cancelar", () => ask(null))));
    input.focus({ preventScroll: true });
    input.select();
  };
  const askWhere = async (copy) => {
    const from = [...path, selected];
    const res = await files.folders();
    if (!res.ok) return say(why(res));
    const choices = [[], ...res.data.map((p) => p.split("/"))]
      .filter((p) => copy || !(join(p) === join(from) || join(p).startsWith(join(from) + "/")));
    const list = el("select", { class: "field", "aria-label": "Carpeta de destino" },
      choices.map((p, i) => el("option", { value: String(i), text: p.length ? (p[0] === "" ? p.slice(2) : p).join(" › ") : "Carpeta personal" })));
    const finish = async () => {
      const to = choices[Number(list.value)];
      const r = copy ? await files.copy(from, to) : await files.move(from, to);
      if (!r.ok) return say(why(r));
      ask(null);
      if (!copy) selected = null;
      return load();
    };
    ask(el("div", { class: "row ask" }, el("span", { text: copy ? "Copiar a:" : "Mover a:" }), list,
      btn(copy ? "Copiar" : "Mover", finish), btn("Cancelar", () => ask(null))));
    list.focus({ preventScroll: true });
    return null;
  };
  const newFolder = async () => {
    for (let n = 1; n < 100; n++) {
      const r = await files.mkdir([...path, `Carpeta ${n}`], false);
      if (r.ok || r.data?.error !== "EEXIST") return done(r);
    }
    return null;
  };
  const toTrash = async (name) => done(await files.trash([...path, name]), () => { selected = null; });
  // D8: the USB sticks there are, and ejecting one.
  async function loadSticks() {
    const res = await files.media();
    const now = res.ok ? res.data.sticks : [];
    if (JSON.stringify(now) === JSON.stringify(sticks)) return;
    sticks = now;
    if (onStick(path) && !sticks.some((s) => s.name === path[1])) return go(documents());
    return drawSide();
  }
  const ejectStick = async (name) => {
    const res = await files.eject(name);
    if (!res.ok) return say(why(res));
    say(`Ya puedes quitar la memoria «${name}».`);
    if (onStick(path) && path[1] === name) go(documents());
    return loadSticks();
  };
  const removeForGood = async (name) => done(await files.remove(name), () => { selected = null; });

  let searchTimer = null;
  const search = () => {
    clearTimeout(searchTimer);
    if (!query.trim()) { found = null; return drawItems(); }
    searchTimer = setTimeout(async () => {
      const asked = query;
      const res = await files.find(asked, inContent);
      if (asked !== query) return;
      found = res.ok ? res.data.results : [];
      drawItems();
    }, 250);
    return null;
  };

  function item(it, at) {
    return el("button", {
      class: "item" + (selected === it.name ? " on" : "") + (it.hidden ? " hidden-file" : ""), type: "button", title: it.name,
      on: {
        click: () => select(it.name),
        dblclick: () => (inTrash ? null : open(it, at)),
        keydown: (e) => {
          if (e.key === "Enter" && selected === it.name && !inTrash) { e.preventDefault(); open(it, at); }
          if (e.key === "F2" && !inTrash) { select(it.name); askRename(); }
          if (e.key === "Delete") (inTrash ? removeForGood : toTrash)(it.name);
        },
      } }, icon(it.type === "link" ? "file" : KIND_ICON[it.kind] || "file", 34), el("span", { text: it.name }));
  }

  function drawItems() {
    grid.classList.toggle("found-list", !!found);
    if (found) {
      grid.replaceChildren(...(found.length ? found.map((f) => {
        const at = f.path.split("/");
        return el("button", { class: "item found", type: "button", title: label(at), on: { click: () => open({ type: f.folder ? "folder" : "file", kind: f.kind }, at) } },
          icon(KIND_ICON[f.kind] || "file", 24), el("span", { text: f.name }),
          el("span", { class: "muted", text: label(at.slice(0, -1)) + (f.line ? ` · «${f.line.trim().slice(0, 50)}»` : "") }));
      }) : [el("p", { class: "muted", text: "Nada coincide." })]));
      return;
    }
    const list = inTrash ? sorted(trashItems) : sorted(entries.filter((e) => hidden || !e.hidden));
    grid.replaceChildren(...(list.length ? list.map((it) => item(it, [...path, it.name]))
      : [el("p", { class: "muted", text: problem || (inTrash ? "La papelera está vacía." : "Esta carpeta está vacía.") })]));
  }

  /** The buttons: always the same ones, those that do not apply now disabled, so that choosing
   *  an entry moves nothing on the screen. */
  function drawActions() {
    const it = selected ? entry(selected) : null;
    const act = (text, fn, on = true) => { const b = btn(text, fn); if (!on) b.disabled = true; return b; };
    const showHidden = el("label", { class: "check" }, el("input", { type: "checkbox", ...(hidden ? { checked: "" } : {}) }), " Ocultos");
    showHidden.firstChild.addEventListener("change", (e) => { hidden = e.target.checked; drawItems(); });
    actions.replaceChildren(...(inTrash ? [
      act("Restaurar", async () => done(await files.restore(it.name), () => { selected = null; }), !!it),
      act("Borrar del todo", () => removeForGood(it.name), !!it),
      act("Vaciar la papelera", async () => done(await files.empty(), () => { selected = null; }), trashItems.length > 0),
    ] : [
      act("Nueva carpeta", newFolder),
      act("Nueva nota", () => sys.openApp("notes", undefined, { folder: path })),
      act("Abrir", () => open(it, [...path, it.name]), !!it),
      act("Renombrar", askRename, !!it),
      act("Mover…", () => askWhere(false), !!it),
      act("Copiar…", () => askWhere(true), !!it),
      act("Mover a la papelera", () => toTrash(it.name), !!it && !onStick(path)),
      el("span", { class: "spacer" }), showHidden,
    ]));
    const origin = inTrash && it ? (it.origin === null ? "No se sabe de dónde venía." : `Venía de ${it.inside ? label(it.origin.split("/").slice(0, -1)) : it.origin}.`) : "";
    where.textContent = inTrash ? `${origin} Lo que hay en la papelera sigue en el disco hasta que la vacíes.`.trim()
      : onStick(path) ? `Estás en la memoria «${path[1]}» (/media/${path[1]}). Expúlsala antes de quitarla.`
      : `Tus archivos están en tu carpeta personal (${info?.home || "~"}), en el disco de este equipo.`;
  }

  /** The side: the home, the usual folders, the trash and (D8) the sticks. */
  function drawSide() {
    side.replaceChildren(
      el("button", { class: "side-item" + (!inTrash && path.length === 0 ? " on" : ""), type: "button", on: { click: () => go([]) } },
        icon("user", 16), el("span", { text: "Carpeta personal" })),
      ...places().map((p) => el("button", {
        class: "side-item" + (!inTrash && join(path) === join(p.path) ? " on" : ""), type: "button", on: { click: () => go(p.path) } },
        icon(PLACE_ICON[p.key] || "folder", 16), el("span", { text: p.name }))),
      el("button", { class: "side-item" + (inTrash ? " on" : ""), type: "button", on: { click: () => go([], true) } },
        icon("trash", 16), el("span", { text: "Papelera" })),
      ...(sticks.length ? [el("p", { class: "side-head muted", text: "Memorias" })] : []),
      ...sticks.map((s) => el("div", { class: "side-stick" },
        el("button", { class: "side-item" + (!inTrash && onStick(path) && path[1] === s.name ? " on" : ""), type: "button", on: { click: () => go(["/media", s.name]) } },
          icon("download", 16), el("span", { text: s.name })),
        el("button", { class: "icon-btn eject", type: "button", title: `Expulsar ${s.name}`, "aria-label": `Expulsar ${s.name}`, on: { click: () => ejectStick(s.name) } },
          el("span", { text: "⏏" })))));
  }

  /** What changes with the folder: the side, the path and the search box. */
  function drawFrame() {
    drawSide();
    const box = el("input", { class: "field search-files", type: "search", value: query, placeholder: "Buscar", "aria-label": "Buscar en tus archivos" });
    box.addEventListener("input", () => { query = box.value; search(); });
    const content = el("label", { class: "check" }, el("input", { type: "checkbox", ...(inContent ? { checked: "" } : {}) }), " en el contenido");
    content.firstChild.addEventListener("change", (e) => { inContent = e.target.checked; search(); });
    crumbs.replaceChildren(...[
      !inTrash && path.length > (onStick(path) ? 2 : 0) ? el("button", { class: "icon-btn", type: "button", "aria-label": "Atrás", on: { click: () => go(path.slice(0, -1)) } }, icon("back", 16)) : null,
      el("span", { text: inTrash ? "Papelera" : label(path) }), el("span", { class: "spacer" }), inTrash ? null : box, inTrash ? null : content,
    ].filter(Boolean));
    drawItems();
    drawActions();
  }

  body.replaceChildren(el("div", { class: "files" }, side, el("div", { class: "files-main" }, crumbs, actions, askBox, grid, where)));
  drawFrame();
  load();
  loadSticks();
  // The shell's ticks (every 2 s): what changed on the disk meanwhile (the terminal, another app);
  // D8: and the sticks that came or went.
  return () => {
    if (!asking && !found && body.isConnected && Date.now() - lastLoad > 4000) {
      load(true);
      loadSticks();
    }
  };
}

/** Notas, over the real files: saved in one go; asks before writing over a file that changed
 *  on the disk since it was opened, or over another one. */
export function mountNotes(body, sys, arg) {
  const { el } = sys;
  if (state === "denied") return denied(body, el);
  let path = arg?.path || null;
  const folder = arg?.folder || documents();
  let expect = null;     // the change time of what was read, to see whether it changed since
  let named = false;     // the person typed a name
  const name = el("input", { class: "name", "aria-label": "Nombre de la nota", value: path ? path.at(-1) : "Nota nueva.txt" });
  const text = el("textarea", { class: "paper", "aria-label": "Texto de la nota", spellcheck: "true" });
  const status = el("span", { class: "muted", role: "status" });
  const extra = el("span");
  const btn = (label, onClick, cls = "btn") => el("button", { class: cls, type: "button", text: label, on: { click: onClick } });
  name.addEventListener("input", () => { named = true; });
  if (path) {
    text.disabled = true;
    files.read(path).then((res) => {
      text.disabled = false;
      if (res.ok) {
        text.value = res.data.text;
        expect = res.data.mtime_ns;
        setTimeout(() => text.focus(), 0);
      } else status.textContent = res.status === 415 ? "No hay ningún programa para abrir esto: no es texto." : why(res);
    });
  }
  async function save(force = null) {
    extra.replaceChildren();
    let file = name.value.trim() || "Nota nueva.txt";
    if (!file.includes(".")) file += ".txt";
    const target = [...(path ? path.slice(0, -1) : folder), file];
    const same = path && join(target) === join(path);
    const mode = force === "replace" || same ? "replace" : path || named ? "new" : "free";
    const res = await files.write(target, text.value, mode, same && force === null ? expect : null);
    if (res.ok) {
      path = res.data.path.split("/");
      expect = res.data.mtime_ns;
      name.value = path.at(-1);
      named = false;
      status.textContent = `Guardada en ${label(path.slice(0, -1))}`;
      return;
    }
    status.textContent = why(res);
    if (res.data?.error === "changed") extra.append(btn("Guardar de todos modos", () => save("replace")));
    if (res.data?.error === "EEXIST") extra.append(btn("Reemplazarlo", () => save("replace")));
  }
  text.addEventListener("keydown", (e) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") { e.preventDefault(); save(); } });
  body.replaceChildren(el("div", { class: "toolbar" }, name, btn("Guardar", () => save(), "btn primary"), status, extra), text);
  if (!path) setTimeout(() => text.focus(), 0);
}

/** The Papelera, over the real trash (~/.local/share/Trash). */
export function mountTrash(body, sys) {
  const { el } = sys;
  if (state === "denied") return denied(body, el);
  const btn = (label, onClick, cls = "btn") => el("button", { class: cls, type: "button", text: label, on: { click: onClick } });
  let items = [];
  let problem = "";
  const draw = () => {
    body.replaceChildren(
      el("div", { class: "toolbar" }, el("span", { text: problem || (items.length ? `${items.length} elemento(s)` : "La papelera está vacía.") }), el("span", { class: "spacer" }),
        items.length ? btn("Vaciar la papelera", async () => { const r = await files.empty(); if (!r.ok) problem = why(r); load(); }) : null),
      el("ul", { class: "events" }, items.map((it) => el("li", {}, icon(KIND_ICON[it.kind] || "file", 18), el("span", { text: it.name }),
        el("span", { class: "muted", text: it.origin === null ? "" : `de ${it.inside ? label(it.origin.split("/").slice(0, -1)) : it.origin}` }),
        btn("Restaurar", async () => { const r = await files.restore(it.name); problem = r.ok ? "" : why(r); load(); }, "link")))));
  };
  const load = async () => {
    const res = await files.trashList();
    items = res.ok ? res.data.items : [];
    if (!res.ok) problem = why(res);
    draw();
  };
  draw();
  load();
  return null;
}
