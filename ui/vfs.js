// The desktop's files: Archivos and Notas use them, and the Papelera keeps what you
// delete. They live on this machine's disk, through the shell server (/vfs, in its state
// folder); only if the server cannot keep them do they stay in this browser
// (localStorage), and the shell says so (`vfs.where()`).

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

/** Reads the files the machine keeps; the first time there are none, it keeps these. */
export async function initVfs() {
  try {
    const r = await fetch("/vfs", { cache: "no-store" });
    if (r.ok) {
      const v = await r.json();
      if (v.tree && typeof v.tree === "object") tree = v.tree;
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
    pending = setTimeout(() => {
      fetch("/vfs", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ tree }) })
        .catch(() => { /* the next change tries again */ });
    }, 400);
    return;
  }
  try { localStorage.setItem(KEY, JSON.stringify(tree)); } catch { /* keeps working in memory */ }
}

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
  /** Moves an entry to the Papelera (or deletes it for good if it is already there). */
  remove(path) {
    const parent = at(path.slice(0, -1));
    const name = path.at(-1);
    if (!parent || !(name in parent)) return false;
    if (path[0] !== "Papelera") tree.Papelera[`${name}`] = parent[name];
    delete parent[name];
    save();
    return true;
  },
  restore(name, to = "Documentos") {
    if (!(name in tree.Papelera)) return false;
    tree[to][name] = tree.Papelera[name];
    delete tree.Papelera[name];
    save();
    return true;
  },
  reset() {
    tree = structuredClone(SEED);
    save();
  },
  /** Every entry whose name contains `query` (case and accents aside): [{ path, name, folder }]. */
  find(query) {
    const fold = (s) => s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "");
    const q = fold(query.trim());
    const out = [];
    const walk = (node, path) => {
      for (const [name, v] of Object.entries(node)) {
        const here = [...path, name];
        const folder = typeof v === "object";
        if (q && fold(name).includes(q)) out.push({ path: here, name, folder });
        if (folder) walk(v, here);
      }
    };
    walk(tree, []);
    return out;
  },
};
