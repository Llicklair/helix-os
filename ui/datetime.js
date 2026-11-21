// ampliacion.md, S2: the date and the time. The bar's clock, the desktop's and Ajustes › Fecha y
// hora show the machine's clock (Date.now(): CLOCK_REALTIME, the firmware's, N13) moved by the
// person's zone's offset, which the shell server reads from the zone files (GET /time, tzdata, the
// same files `date` reads), drawn as UTC: so it says what `date` says, whatever zone the kiosk runs
// in. Where the server has no zone files (the prototype on Windows) the offset is null, and the
// zone goes to Intl instead. Asked again every minute and right after the offset changes.

let t = null;              // the last GET /time
let asked = 0;
const panels = new Set();
const APPROVE = "Lo apruebas tú, una vez, en la consola de la persona: pulsa Ctrl+Alt+H y luego A.";

export function timeState() { return t && { ...t }; }

export async function refreshTime() {
  asked = Date.now();
  try {
    const r = await fetch("/time", { cache: "no-store" });
    if (r.status !== 423) t = r.ok ? await r.json() : null;
  } catch { t = null; }
  tick(true);
  for (const p of [...panels]) {
    if (p.isConnected) p.draw();
    else panels.delete(p);
  }
  return t;
}

function knownZone(zone) {
  try {
    new Intl.DateTimeFormat("es-ES", { timeZone: zone });
    return true;
  } catch { return false; }
}

/** The instant to show, and the zone to draw it in: UTC moved by the offset, or the zone itself. */
function now() {
  if (t && Number.isFinite(t.offset_s)) return { d: new Date(Date.now() + t.offset_s * 1000), timeZone: "UTC" };
  if (t?.zone && knownZone(t.zone)) return { d: new Date(), timeZone: t.zone };
  return { d: new Date(), timeZone: undefined };
}

/** "14:05" (or with seconds), as the person's zone says it now. */
export function timeText(seconds = false) {
  const { d, timeZone } = now();
  return d.toLocaleTimeString("es-ES", { hour: "2-digit", minute: "2-digit", ...(seconds ? { second: "2-digit" } : {}), timeZone });
}

/** The date, as the person's zone says it now, in the form `options` asks. */
export function dateText(options) {
  const { d, timeZone } = now();
  return d.toLocaleDateString("es-ES", { ...options, timeZone });
}

const capital = (s) => s.charAt(0).toUpperCase() + s.slice(1);

function tick(fresh) {
  const set = (id, text) => { const e = document.getElementById(id); if (e && e.textContent !== text) e.textContent = text; };
  set("tray-time", timeText());
  set("tray-date", dateText({ day: "numeric", month: "short" }));
  set("w-time", timeText());
  set("w-date", capital(dateText({ weekday: "long", day: "numeric", month: "long" })));
  for (const p of panels) p.tick?.();
  if (fresh) return;
  const changes = t?.next_change_ms && Date.now() >= t.next_change_ms;
  if (changes || Date.now() - asked >= 59000) refreshTime();
}

// ampliacion.md, Z1: the bar and the desktop say hours and minutes, so the clocks wake when a minute
// begins; each second only while a panel that shows the seconds is open (Ajustes › Fecha y hora).
let timer = null;
function schedule() {
  clearTimeout(timer);
  const every = panels.size ? 1000 : 60000;
  timer = setTimeout(() => { tick(false); schedule(); }, every - (Date.now() % every) + 20);
}

/** The clocks of the bar and the desktop: drawn now, and again at each minute. */
export function initTime() {
  tick(true);
  refreshTime();
  schedule();
}

async function post(body) {
  try {
    const r = await fetch("/time", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    return { status: r.status, data: await r.json().catch(() => ({})) };
  } catch { return { status: 0, data: {} }; }
}

const ago = (ms) => {
  const m = Math.round((Date.now() - ms) / 60000);
  return m < 1 ? "hace un momento" : m < 60 ? `hace ${m} min` : `hace ${Math.round(m / 60)} h`;
};

/** Ajustes › Fecha y hora: the time and the date, the zone, and the network time. */
export function datetimePanel(el) {
  const box = el("div", { class: "datetime-panel" });
  const big = el("div", { class: "datetime-now mono" });
  const day = el("div", { class: "datetime-day" });
  const say = el("p", { role: "status", class: "datetime-said" });
  box.tick = () => {
    big.textContent = timeText(true);
    day.textContent = capital(dateText({ weekday: "long", day: "numeric", month: "long", year: "numeric" }));
  };
  box.draw = () => {
    box.tick();
    const parts = [el("div", { class: "setting" }, big, day)];
    if (!t) {
      parts.push(el("p", { class: "muted", text: "No he podido preguntar al equipo por su hora." }));
      return box.replaceChildren(...parts, say);
    }
    const zones = t.zones?.length ? t.zones : [[t.zone, t.label]];
    const select = el("select", { class: "field", "aria-label": "Zona horaria", on: { change: async (e) => {
      const r = await post({ zone: e.target.value });
      say.textContent = r.status === 200 ? (r.data.kept ? "Hecho: tu zona queda guardada en tu casa." : "Hecho.") : "No he podido cambiar la zona.";
      refreshTime();
    } } }, zones.map(([id, name]) => el("option", { value: id, text: name })));
    select.value = t.zone;
    const offset = Number.isFinite(t.offset_s)
      ? `UTC${t.offset_s < 0 ? "−" : "+"}${String(Math.floor(Math.abs(t.offset_s) / 3600)).padStart(2, "0")}:${String(Math.abs(t.offset_s) % 3600 / 60).padStart(2, "0")}${t.abbr ? ` (${t.abbr})` : ""}`
      : "";
    parts.push(el("div", { class: "setting" }, el("h3", { text: "Zona horaria" }), el("div", { class: "row" }, select,
      el("span", { class: "muted datetime-offset", text: offset }))));
    const s = t.sync || {};
    const source = el("div", { class: "setting datetime-sync" }, el("h3", { text: "De dónde sale la hora" }),
      el("p", { text: "Del reloj de este equipo, el de su firmware, que Hélix toma como hora universal (UTC)." }));
    if (s.set_ms !== null && s.set_ms !== undefined && s.moved_ms !== null && s.moved_ms !== undefined) {
      source.append(el("p", { class: "muted", text: `Puesta en hora por la red desde que arrancó: se movió ${s.moved_ms} ms.` }));
    }
    if (!s.available) {
      source.append(el("p", { class: "muted", text: "Ponerla en hora por la red no se puede aquí: este escritorio no corre sobre el núcleo de Hélix." }));
    } else if (s.allowed) {
      source.append(el("p", { text: "Ponerla en hora por la red: activado. Cuando la red está encendida, Hélix pregunta la hora a un servidor de fuera (SNTP) cada hora." }));
      if (s.last) source.append(el("p", { class: "muted", text: `La última vez, ${ago(s.last.time_ms)}: ${s.last.line}` }));
      const row = el("div", { class: "row" });
      if (s.network) {
        row.append(el("button", { class: "btn", type: "button", text: "Poner en hora ahora", on: { click: async () => {
          say.textContent = "Preguntando…";
          const r = await post({ now: true });
          say.textContent = r.status === 200 ? (r.data.said?.line || "Hecho.") : "No he podido ponerla en hora.";
          refreshTime();
        } } }));
      } else {
        source.append(el("p", { class: "muted", text: "Ahora la red está apagada: se pondrá en hora cuando la enciendas." }));
      }
      row.append(el("button", { class: "btn", type: "button", text: "Desactivar", disabled: s.pending ? "" : null,
        on: { click: () => propose(false) } }));
      source.append(row);
    } else if (s.pending === "on") {
      source.append(el("p", { text: "Ponerla en hora por la red: esperando tu aprobación." }), el("p", { class: "muted", text: APPROVE }));
    } else {
      source.append(
        el("p", { text: "Ponerla en hora por la red: desactivado." }),
        el("p", { class: "muted", text: `Para hacerlo, Hélix preguntaría la hora a un servidor de fuera (SNTP, pool.ntp.org), solo con la red encendida. ${APPROVE}` }),
        el("div", { class: "row" }, el("button", { class: "btn primary", type: "button", text: "Activar", disabled: t.can_propose ? null : "",
          on: { click: () => propose(true) } })));
    }
    parts.push(source);
    box.replaceChildren(...parts, say);
  };
  async function propose(on) {
    const r = await post({ sync: on });
    say.textContent = r.status === 200 ? `Propuesto (propuesta ${r.data.proposal}). ${APPROVE}`
      : r.status === 501 ? "Aquí no se puede: este escritorio no corre sobre el núcleo de Hélix." : "No he podido proponerlo.";
    refreshTime();
  }
  panels.add(box);
  box.draw();
  refreshTime();
  schedule(); // its seconds, from now on
  return box;
}

