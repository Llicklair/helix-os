// The desktop's files: Archivos, Notas and the Terminal use them, and the Papelera keeps
// what you delete, with where it came from, to put it back there (hito H3). They live on
// this machine's disk, through the shell server (/vfs, in its state folder); only if the
// server cannot keep them do they stay in this browser (localStorage), and the shell says
// so (`vfs.where()`).

const KEY = "helix.vfs.v1";
let onDisk = false;
let pending = null;

const SEED = {
  Documentos: {
    "Bienvenida.txt": "Hola. Esto es Hélix, un prototipo de escritorio.\n\nAquí nada tiene permiso para nada salvo que se lo concedas, nada sale de tu equipo sin que lo pidas, y el sistema inmune vigila lo que se aparta de lo normal y te explica por qué.\n\nPrueba el buscador del menú de inicio: «tema claro», «abre notas», «¿qué pasa?».",
    "Ideas.txt": "- Probar el sistema inmune con LID-DS\n- Elegir licencia\n- Llevar helix a una máquina real\n",
  },
  Descargas: {},
  Imágenes: {},
  Música: {},
  Papelera: {},
};

function load() {
  try {
    const v = JSON.parse(localStorage.getItem(KEY));
    if (v && typeof v === "object") return v;
  } catch { /* private window, blocked storage: start from the seed */ }
  return structuredClone(SEED);
}

let tree = load();
/** What is in the Papelera: its name there -> { from: the folder it was in, name }. */
let trash = {};
/** The places at the top: they cannot be renamed, moved or deleted. */
export const PLACES = Object.keys(SEED);

/** Reads the files the machine keeps; the first time there are none, it keeps these. */
export async function initVfs() {
  try {
    const r = await fetch("/vfs", { cache: "no-store" });
    if (r.ok) {
      const v = await r.json();
      if (v.tree && typeof v.tree === "object") tree = v.tree;
      if (v.trash && typeof v.trash === "object") trash = v.trash;
      onDisk = true;
    } else if (r.status === 404) {
      onDisk = true;
      save();
    }
  } catch { /* no server: the files stay in this browser */ }
}

function save() {
  if (onDisk) {
    // Many changes in a row (typing a note) become one write.
    clearTimeout(pending);
    pending = setTimeout(flush, 400);
    return;
  }
  try { localStorage.setItem(KEY, JSON.stringify(tree)); } catch { /* keeps working in memory */ }
}

/** Writes what is pending now (before the desktop locks, for one). */
export async function flush() {
  clearTimeout(pending);
  if (!onDisk) return;
  await fetch("/vfs", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ tree, trash }) })
    .catch(() => { /* the next change tries again */ });
}

/** A name not taken in `folder`: "nota.txt", else "nota (2).txt", "nota (3).txt" ... */
function free(folder, name) {
  if (!(name in folder)) return name;
  const dot = name.lastIndexOf(".");
  const [base, ext] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let n = 2; ; n++) if (!(`${base} (${n})${ext}` in folder)) return `${base} (${n})${ext}`;
}

const validName = (name) => typeof name === "string" && name.trim() !== "" && !name.includes("/") && name !== "." && name !== "..";
const isPlace = (path) => path.length === 1 && PLACES.includes(path[0]);
/** Whether `inner` is `outer` or inside it. */
const within = (inner, outer) => outer.every((part, i) => inner[i] === part);

function at(path) {
  let node = tree;
  for (const part of path) {
    if (!node || typeof node !== "object" || !(part in node)) return undefined;
    node = node[part];
  }
  return node;
}

export const vfs = {
  /** Where the files are kept, in words. */
  where() {
    return onDisk ? "en el disco de este equipo" : "solo en este navegador";
  },
  /** Entries of a folder: [{ name, folder }]. */
  list(path) {
    const node = at(path);
    if (!node || typeof node !== "object") return [];
    return Object.keys(node).sort((a, b) => a.localeCompare(b, "es"))
      .map((name) => ({ name, folder: typeof node[name] === "object" }));
  },
  read(path) {
    const v = at(path);
    return typeof v === "string" ? v : undefined;
  },
  write(path, text) {
    const parent = at(path.slice(0, -1));
    if (!parent || typeof parent !== "object") return false;
    parent[path.at(-1)] = String(text);
    save();
    return true;
  },
  mkdir(path) {
    const parent = at(path.slice(0, -1));
    if (!parent || typeof parent !== "object" || path.at(-1) in parent) return false;
    parent[path.at(-1)] = {};
    save();
    return true;
  },
  isFolder(path) {
    const v = at(path);
    return !!v && typeof v === "object";
  },
  exists(path) {
    return at(path) !== undefined;
  },
  /** Moves an entry to the Papelera, remembering where it was (or deletes it for good if
   *  it is already there). */
  remove(path) {
    const parent = at(path.slice(0, -1));
    const name = path.at(-1);
    if (!parent || !(name in parent) || isPlace(path)) return false;
    if (path[0] !== "Papelera") {
      const there = free(tree.Papelera, name);
      tree.Papelera[there] = parent[name];
      trash[there] = { from: path.slice(0, -1), name };
    } else delete trash[name];
    delete parent[name];
    save();
    return true;
  },
  /** Puts `name` back from the Papelera where it was (its folders made again if they are
   *  gone), under a free name if that one is taken there. Gives the path it went to. */
  restore(name) {
    if (!(name in tree.Papelera)) return null;
    const origin = trash[name] || { from: ["Documentos"], name };
    let folder = tree;
    let from = [];
    for (const part of origin.from) {
      if (!(part in folder)) folder[part] = {};
      if (typeof folder[part] !== "object") { folder = tree.Documentos; from = ["Documentos"]; break; }
      folder = folder[part];
      from.push(part);
    }
    const to = free(folder, origin.name);
    folder[to] = tree.Papelera[name];
    delete tree.Papelera[name];
    delete trash[name];
    save();
    return [...from, to];
  },
  /** Where `name` in the Papelera came from, as a path of folders. */
  origin(name) {
    return trash[name]?.from || null;
  },
  rename(path, name) {
    const parent = at(path.slice(0, -1));
    if (!parent || !(path.at(-1) in parent) || isPlace(path) || path[0] === "Papelera" || !validName(name) || name in parent) return false;
    parent[name] = parent[path.at(-1)];
    delete parent[path.at(-1)];
    save();
    return true;
  },
  /** Moves an entry into the folder `to`, under `name` (its own by default). Never over
   *  something that is there, and never a folder into itself. */
  move(path, to, name = path.at(-1)) {
    const parent = at(path.slice(0, -1));
    const dest = at(to);
    if (!parent || !(path.at(-1) in parent) || isPlace(path) || !dest || typeof dest !== "object"
        || !validName(name) || name in dest || within(to, path) || to[0] === "Papelera" || path[0] === "Papelera") return false;
    dest[name] = parent[path.at(-1)];
    delete parent[path.at(-1)];
    save();
    return true;
  },
  /** Copies an entry into the folder `to`; a taken name becomes a free one. Gives the new path. */
  copy(path, to, name = path.at(-1)) {
    const v = at(path);
    const dest = at(to);
    if (v === undefined || !dest || typeof dest !== "object" || !validName(name) || within(to, path) || to[0] === "Papelera") return null;
    const there = free(dest, name);
    dest[there] = structuredClone(v);
    save();
    return [...to, there];
  },
  reset() {
    tree = structuredClone(SEED);
    trash = {};
    save();
  },
  /** Every entry whose name contains `query`, or with `content` also every file whose text
   *  does (case and accents aside): [{ path, name, folder, line }], `line` where the text
   *  has it. */
  find(query, { content = false } = {}) {
    const fold = (s) => s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "");
    const q = fold(query.trim());
    const out = [];
    const walk = (node, path) => {
      for (const [name, v] of Object.entries(node)) {
        const here = [...path, name];
        const folder = typeof v === "object";
        if (q && fold(name).includes(q)) out.push({ path: here, name, folder });
        else if (q && content && !folder) {
          const line = v.split("\n").find((l) => fold(l).includes(q));
          if (line !== undefined) out.push({ path: here, name, folder, line });
        }
        if (folder) walk(v, here);
      }
    };
    walk(tree, []);
    return out;
  },
};
