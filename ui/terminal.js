// The Terminal (hito H2): commands of its own, over the desktop's files (the same ones
// Archivos shows) and over what the shell server says about the machine (/system,
// /processes, as Acerca de and Monitor). It runs no program of the machine: the server has
// no way to run one, and does not get one. Its output is text, never HTML.

import { PLACES, vfs } from "./vfs.js";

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
