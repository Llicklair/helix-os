// C1 (docs/ampliacion.md): the windows of programs, which helix-display draws over this page.
// The taskbar shows them next to the page's own apps; Inicio lists the programs of this machine
// and opens them; and helix-display is told where this page has to stay over its windows (the
// bars, and what opens over everything: Inicio, the search, notifications, menus, dialogs) and
// where windows may be maximized. All through serve.py (serve_windows.py). Without helix-display
// (this page in a browser), nothing of this shows.

const $ = (id) => document.getElementById(id);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function post(url, body) {
  try {
    return await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
  } catch {
    return null;
  }
}

/** The page's parts that go over the windows, and the work area, as helix-display takes them. */
function regions() {
  const W = window.innerWidth;
  const H = window.innerHeight;
  const box = (e) => {
    const r = e.getBoundingClientRect();
    return [Math.floor(r.left), Math.floor(r.top), Math.ceil(r.width), Math.ceil(r.height)];
  };
  const shown = (id) => $(id) && !$(id).hidden;
  const hud = $("hud").getBoundingClientRect();
  const bar = $("taskbar").getBoundingClientRect();
  const top = document.documentElement.dataset.bar === "top";
  // Where windows go and are maximized: between the bars.
  const y0 = Math.ceil(top ? bar.bottom + 6 : hud.bottom);
  const y1 = Math.floor(top ? H : bar.top - 6);
  const area = [0, y0, W, Math.max(1, y1 - y0)];
  // Over everything: Inicio, a dialog, the lock and the first boot's assistant.
  if (["start", "dialog", "lock", "setup"].some(shown)) return { area, rects: [[0, 0, W, H]] };
  // The bars. (Not the labels over the taskbar's buttons: the page under them would cut a box out
  // of a window that passes there.)
  const rects = [box($("hud")), box($("taskbar")), box($("search"))];
  for (const id of ["search-panel", "center", "menu"]) if (shown(id)) rects.push(box($(id)));
  for (const t of $("toasts").children) rects.push(box(t));
  return { area, rects: rects.filter((r) => r[2] > 0 && r[3] > 0).slice(0, 16) };
}

// J1 (docs/ampliacion.md): the programs serve.py can open here, from GET /apps. A page app that has
// one of its own on this machine (the globe, «Navegador»: helix-web) opens that instead.
const launchable = new Set();
// Not `tell`: initWindows has a function of that name (it tells helix-display the page's regions),
// and an assignment to `tell` in it replaced that one, so its start threw and never asked GET /apps.
let warn = null;

/** Opens program `id` of this machine if serve.py can; false if not here (the page's app then). */
export function launchNative(id, name) {
  if (!launchable.has(id)) return false;
  post("/launch", { id }).then(async (r) => {
    if (r?.ok) return;
    const why = r ? await r.json().catch(() => ({})) : {};
    warn?.({ title: name, text: why.approval
      ? "Este programa no es del sistema: apruébalo en tu consola (Ctrl+Alt+H) y ábrelo otra vez."
      : "No he podido abrirlo." });
  });
  return true;
}

export function initWindows({ el, icon, notify, closeStart }) {
  warn = notify;
  let windows = [];
  // The window of a program that had the keyboard last. A press on the taskbar gives the keyboard
  // to this page before the click arrives: that window is still the one in front.
  let front = null;
  let lastArea = "";
  let lastRects = "";
  let watching = false;
  const bar = el("div", { id: "task-native", style: "display:flex;gap:4px" });
  $("task-apps").after(bar);
  const buttons = new Map(); // window id -> its button, kept while the window is there

  const glyph = (app, hasIcon, size) => hasIcon && app
    ? el("img", { src: `/apps/${encodeURIComponent(app)}/icon`, width: String(size), height: String(size), alt: "" })
    : icon("maximize", size);

  const act = async (id, what) => {
    const r = await post(`/windows/${id}/${what}`);
    if (r && r.status === 404) notify({ title: "Ventanas", text: "Esa ventana ya no está.", quiet: true });
  };
  const current = (id) => windows.find((w) => w.id === id);
  const inFront = (w) => w && w.id === front && w.state !== "minimized";

  function button(id) {
    const b = el("button", { class: "task open", type: "button", "data-window": String(id), on: {
      // Decided when the click comes, with the list as it is then.
      click: () => act(id, inFront(current(id)) ? "minimize" : "focus"),
      contextmenu: (e) => {
        e.preventDefault();
        e.stopPropagation();
        const w = current(id);
        if (!w) return;
        const menu = $("menu");
        const item = (text, what) => el("button", { type: "button", text, on: { click: () => { menu.hidden = true; act(id, what); } } });
        menu.replaceChildren(item("Traer al frente", "focus"), item("Minimizar", "minimize"),
          item(w.state === "maximized" ? "Restaurar" : "Maximizar", "maximize"), item("Cerrar", "close"));
        Object.assign(menu.style, { left: e.clientX + "px", top: Math.max(8, e.clientY - 180) + "px" });
        menu.hidden = false;
      },
    } });
    buttons.set(id, b);
    return b;
  }

  // The buttons are kept and changed, not made again: a click that comes while the list changes
  // still finds its button.
  function render() {
    const focused = windows.find((w) => w.focused);
    if (focused) front = focused.id;
    else if (!windows.some((w) => w.id === front && w.state !== "minimized")) front = null;
    for (const [id, b] of buttons) {
      if (!current(id)) {
        b.remove();
        buttons.delete(id);
      }
    }
    windows.forEach((w, i) => {
      const b = buttons.get(w.id) || button(w.id);
      const label = w.title || w.name || w.app_id || "Ventana";
      b.className = "task open" + (inFront(w) ? " active" : "");
      b.setAttribute("data-label", label);
      b.setAttribute("aria-label", label);
      const look = `${w.app || ""}|${w.icon}`;
      if (b.dataset.look !== look) {
        b.dataset.look = look;
        b.replaceChildren(glyph(w.app, w.icon, 22));
      }
      if (bar.children[i] !== b) bar.insertBefore(b, bar.children[i] || null);
    });
  }

  // Where this page stays over the windows: told again whenever it changes.
  let queued = false;
  function tell() {
    if (queued) return;
    queued = true;
    requestAnimationFrame(async () => {
      queued = false;
      const { area, rects } = regions();
      const a = JSON.stringify(area);
      const r = JSON.stringify(rects);
      if (a !== lastArea) {
        lastArea = a;
        await post("/windows/area", { x: area[0], y: area[1], w: area[2], h: area[3] });
      }
      if (r !== lastRects) {
        lastRects = r;
        await post("/windows/top", { rects });
      }
    });
  }

  function watchRegions() {
    if (watching) return;
    watching = true;
    const seen = new MutationObserver(tell);
    for (const id of ["start", "dialog", "lock", "setup", "search-panel", "center", "menu"]) {
      if ($(id)) seen.observe($(id), { attributes: true, attributeFilter: ["hidden", "style", "class"] });
    }
    seen.observe($("toasts"), { childList: true });
    seen.observe(document.documentElement, { attributes: true, attributeFilter: ["data-bar"] });
    const sized = new ResizeObserver(tell);
    for (const id of ["taskbar", "search", "hud"]) sized.observe($(id));
    window.addEventListener("resize", tell);
    tell();
  }

  // Inicio: the programs of this machine.
  async function loadApps() {
    let list;
    try {
      list = await (await fetch("/apps", { cache: "no-store" })).json();
    } catch {
      return;
    }
    if (!list.can_launch || !list.apps?.length) return;
    for (const a of list.apps) launchable.add(a.id);
    const tiles = el("div", { id: "start-native", class: "tiles" }, list.apps.map((a) => el("button", {
      class: "tile", type: "button", "data-app": a.id,
      on: { click: async () => {
        closeStart();
        const r = await post("/launch", { id: a.id });
        if (r?.ok) return;
        const why = r ? await r.json().catch(() => ({})) : {};
        notify({ title: a.name, text: why.approval
          ? "Este programa no es del sistema: apruébalo en tu consola (Ctrl+Alt+H) y ábrelo otra vez."
          : "No he podido abrirlo." });
      } } }, glyph(a.id, a.icon, 26), el("span", { text: a.name }))));
    $("start-all").after(el("h3", { text: "Programas de este equipo" }), tiles);
  }

  // The list of windows, as it changes: helix-display says when (a request that waits).
  (async () => {
    let version = -1;
    for (;;) {
      let r = null;
      try {
        r = await fetch(`/windows?wait=${version}`, { cache: "no-store" });
      } catch { /* the server, restarting */ }
      if (!r || !r.ok) {
        await sleep(5000); // locked (423), or no server
        continue;
      }
      const data = await r.json();
      if (!data.available) return; // no helix-display here: nothing to show
      if (version === -1) {
        watchRegions();
        loadApps();
      }
      version = data.version;
      windows = data.windows;
      render();
    }
  })();
}
