// The first boot's assistant (docs/sistema.md, hito I). Until the shell server says the first
// boot is done (/setup), it covers the desktop, as the lock screen does, and asks four things:
// the keyboard layout, the time zone, the person's name and the desktop's password, and it says
// what the immune system is learning meanwhile. On a Hélix machine the server leaves the layout
// and the zone for a root unit (helix-setup), which applies them and opens the desktop's session
// again: the page comes back at the same step. It can be skipped; everything is in Ajustes too.
import { accountLock, hasPassword, lockState, setPassword } from "./session.js";

const $ = (id) => document.getElementById(id);
const STEPS = [["keyboard", "Teclado"], ["zone", "Hora"], ["you", "Tú"], ["immune", "Sistema inmune"]];

let state = null; // what /setup says
let deps = null;  // what the shell gives: el, icon, immune(), named(name)
let step = "keyboard";
let said = "";    // what the step said last (a change being applied, a field left wrong)

async function getSetup() {
  try {
    const r = await fetch("/setup", { cache: "no-store" });
    return r.ok ? await r.json() : null;
  } catch {
    return null;
  }
}

/** Says to the server what the assistant chose: {keyboard, timezone, name, step, done}. */
export async function chooseSetup(body) {
  try {
    const r = await fetch("/setup", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    return { status: r.status, data: await r.json().catch(() => ({})) };
  } catch {
    return { status: 0, data: {} };
  }
}

/** What the setup is (for Ajustes): the lists, what is chosen and what the machine has. */
export const setupState = getSetup;

/** Opens the assistant if the first boot is not done. Whether it did. */
export async function startSetup(d) {
  const s = await getSetup();
  if (!s || s.done) return false;
  state = s;
  deps = d;
  step = s.step || "keyboard";
  await lockState();
  $("setup").hidden = false;
  draw();
  setInterval(drawImmune, 2000);
  return true;
}

function finish() {
  $("setup").hidden = true;
  $("setup").replaceChildren();
}

function go(to) {
  step = to;
  said = "";
  chooseSetup({ step });
  draw();
}

/** The layout or zone chosen: on a Hélix machine, the session opens again with it. */
async function apply(body) {
  const { status, data } = await chooseSetup({ ...body, step });
  if (status !== 200) {
    said = "No he podido hablar con el equipo.";
  } else if (data.applying) {
    said = "Lo aplico en el equipo: el escritorio se vuelve a abrir en unos segundos.";
  } else {
    said = "En este navegador no se aplica; en un equipo Hélix, sí.";
  }
  Object.assign(state, body.keyboard ? { keyboard: body.keyboard } : { timezone: body.timezone });
  draw();
}

const nameOf = (list, id) => (list.find(([k]) => k === id) || [id, id])[1];

function keyboardStep(el) {
  const now = state.keyboard || state.applied.keyboard;
  return [
    el("h2", { text: "¿Qué teclado tienes?" }),
    el("p", { class: "muted", text: `Ahora el equipo usa: ${nameOf(state.layouts, state.applied.keyboard)}.` }),
    el("div", { class: "row setup-choices" }, state.layouts.map(([id, label]) => el("button", {
      class: "btn" + (id === now ? " primary" : ""), type: "button", text: label, "aria-pressed": String(id === now),
      on: { click: () => apply({ keyboard: id }) } }))),
    el("input", { id: "setup-try", class: "field setup-try", type: "text", "aria-label": "Prueba el teclado", placeholder: "Escribe aquí para probarlo (ñ, ç, ü…)" }),
  ];
}

function zoneStep(el) {
  const now = state.timezone || state.applied.timezone;
  const select = el("select", { class: "field", "aria-label": "Zona horaria", on: { change: (e) => apply({ timezone: e.target.value }) } },
    state.zones.map(([id, label]) => el("option", { value: id, text: label })));
  select.value = now;
  let there = "";
  try {
    there = new Date().toLocaleTimeString("es-ES", { timeZone: now, hour: "2-digit", minute: "2-digit" });
  } catch { /* a zone this browser does not know */ }
  return [
    el("h2", { text: "¿Dónde estás?" }),
    el("p", { class: "muted", text: `Ahora el reloj del equipo va con: ${nameOf(state.zones, state.applied.timezone)}.` }),
    select,
    there ? el("p", { text: `Allí son las ${there}.` }) : null,
  ];
}

function youStep(el) {
  const name = el("input", { id: "setup-name", class: "field", type: "text", maxlength: "40", "aria-label": "Tu nombre", placeholder: "Tu nombre", value: state.name || "" });
  const has = hasPassword();
  const pass = has ? null : el("input", { id: "setup-password", class: "field", type: "password", autocomplete: "new-password", "aria-label": "Contraseña", placeholder: "Contraseña (4 caracteres o más)" });
  const again = has ? null : el("input", { id: "setup-again", class: "field", type: "password", autocomplete: "new-password", "aria-label": "Repite la contraseña", placeholder: "Repítela" });
  const next = async () => {
    const n = name.value.trim();
    if (!n) {
      said = "Dime cómo te llamas (o salta este paso).";
      return draw();
    }
    if (pass && (pass.value || again.value)) {
      if (pass.value !== again.value) {
        said = "Las dos contraseñas no son iguales.";
        return draw();
      }
      const r = await setPassword(null, pass.value);
      if (r !== "ok") {
        said = r === "short" ? "La contraseña tiene que tener 4 caracteres o más." : "No he podido guardar la contraseña.";
        return draw();
      }
    }
    const { status } = await chooseSetup({ name: n, step: "immune" });
    if (status !== 200) {
      said = "No he podido guardar tu nombre.";
      return draw();
    }
    state.name = n;
    deps.named(n);
    go("immune");
  };
  for (const input of [name, pass, again]) input?.addEventListener("keydown", (e) => { if (e.key === "Enter") next(); });
  return {
    body: [
      el("h2", { text: "¿Cómo te llamas?" }),
      el("p", { class: "muted", text: "Tu nombre sale en el menú de inicio y en la pantalla de bloqueo." }),
      name,
      el("h3", { text: "La contraseña del escritorio" }),
      el("p", { class: "muted", text: accountLock()
        ? "El escritorio se bloquea con la contraseña de tu cuenta, la de entrar: se cambia en Ajustes › Personas."
        : has
        ? "El escritorio ya tiene contraseña: se cambia en Ajustes."
        : "Opcional. Con ella, el escritorio se bloquea y, mientras lo está, el equipo no da nada sin ella. El equipo guarda solo una huella (scrypt), nunca la contraseña." }),
      el("div", { class: "row" }, pass, again),
    ],
    next,
  };
}

/** What the immune system is doing, in words: learning (and how long it has left), what it
 *  learned, or that there is none to see. */
function immuneWords() {
  const w = deps.immune();
  if (w.learning && !w.learning.done) {
    const left = Math.max(0, Math.round(w.learning.secs - w.learning.elapsed));
    return { head: "Estoy aprendiendo cómo es este equipo", text: `Me quedan ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}. Miro qué hace normalmente para reconocer después lo que se salga de ahí. Mientras, las reglas ya bloquean en el núcleo.`, progress: w.learning.elapsed / w.learning.secs };
  }
  if (w.learned && w.learned.traces !== null) {
    const programs = w.learned.programs.map((p) => p.name).join(", ");
    return { head: "Ya he aprendido lo normal de este equipo", text: `He aprendido ${w.learned.traces} trazas de ${w.learned.count} ${w.learned.count === 1 ? "programa" : "programas"}${programs ? ` (${programs})` : ""}. Ahora vigilo con eso: si algo se aparta, te lo explico.`, progress: 1 };
  }
  return { head: w.head, text: w.summary, progress: null };
}

function drawImmune() {
  if (!deps || $("setup").hidden) return;
  const box = $("setup-immune");
  if (!box) return;
  const { el } = deps;
  const words = immuneWords();
  // ampliacion.md, Z1: drawn again only when it says something else (each change paints again).
  const key = `${words.head}|${words.text}|${words.progress === null ? "" : Math.min(1, words.progress).toFixed(3)}`;
  if (box.dataset.drawn === key) return;
  box.dataset.drawn = key;
  const bar = words.progress === null ? [] : [el("progress", { max: "1", value: String(Math.min(1, words.progress)) })];
  box.replaceChildren(el("strong", { text: words.head }), el("span", { text: " " + words.text }), ...bar);
  // The last step says it big too.
  if ($("setup-immune-head")) {
    $("setup-immune-head").textContent = words.head;
    $("setup-immune-text").textContent = words.text;
  }
}

function immuneStep(el) {
  const words = immuneWords();
  return [
    el("h2", { id: "setup-immune-head", text: words.head }),
    el("p", { id: "setup-immune-text", text: words.text }),
    el("p", { class: "muted", text: "Esto lo hace Hélix solo, en tu equipo, y no sale de él. Lo ves y lo cambias todo en Seguridad." }),
  ];
}

function draw() {
  const { el } = deps;
  const at = STEPS.findIndex(([k]) => k === step);
  let body;
  let next = () => go(STEPS[at + 1][0]);
  if (step === "keyboard") body = keyboardStep(el);
  else if (step === "zone") body = zoneStep(el);
  else if (step === "you") ({ body, next } = youStep(el));
  else body = immuneStep(el);
  const last = at === STEPS.length - 1;
  const done = async () => {
    await chooseSetup({ done: true, step });
    finish();
  };
  $("setup").replaceChildren(el("div", { class: "setup-card", role: "dialog", "aria-label": "Primer arranque" },
    el("div", { class: "setup-head" }, deps.icon("helix", 28), el("div", {},
      el("h1", { text: "Te doy la bienvenida a Hélix" }),
      el("p", { class: "muted", text: "Unos pasos y el equipo es tuyo. Todo se cambia después en Ajustes." }))),
    el("ol", { class: "setup-steps" }, STEPS.map(([k, label], i) => el("li", {
      class: k === step ? "on" : i < at ? "done" : "", "aria-current": k === step ? "step" : null, text: label }))),
    el("div", { class: "setup-body" }, body, said ? el("p", { class: "setup-said", role: "status", text: said }) : null),
    el("p", { id: "setup-immune", class: "setup-immune" }),
    el("div", { class: "row setup-foot" },
      el("button", { class: "btn", type: "button", text: "Saltar", on: { click: done } }),
      el("span", { class: "spacer" }),
      at > 0 ? el("button", { class: "btn", type: "button", text: "Atrás", on: { click: () => go(STEPS[at - 1][0]) } }) : null,
      el("button", { class: "btn primary", type: "button", text: last ? "Empezar" : "Siguiente", on: { click: last ? done : next } }))));
  drawImmune();
  if (step === "keyboard") $("setup-try")?.focus({ preventScroll: true });
}
