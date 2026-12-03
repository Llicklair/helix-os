// The greeter (docs/ampliacion.md, L1): who may enter this machine, the people of /etc/passwd
// (from 1000 on), each with their name and their initial in a circle of their color. One is
// chosen (a click, or the arrows or Tab and Enter), the password is typed, and the shell server
// (serve.py --greeter) passes it to helix-session, which asks the kernel. Wrong: «Contraseña
// incorrecta», when the kernel says so (2 s). Nothing here moves by itself, and there is no clock:
// two pictures of it can be the same (B1). The list is asked again every few seconds, for a person
// made meanwhile (U2).
import { icon } from "./icons.js";

const $ = (id) => document.getElementById(id);
let people = [];
let shownList = "";
let chosen = null;
let busy = false;

function avatar(p, big) {
  const a = document.createElement("span");
  a.className = big ? "avatar big" : "avatar";
  a.textContent = p.initial || "?";
  a.style.background = p.color;
  a.setAttribute("aria-hidden", "true");
  return a;
}

function buttons() {
  return [...$("people").querySelectorAll("button.person")];
}

function render() {
  const focused = document.activeElement?.dataset?.name;
  const list = $("people");
  list.replaceChildren(...people.map((p) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "person";
    b.dataset.name = p.name;
    b.setAttribute("aria-label", `${p.full} (${p.name})`);
    const name = document.createElement("span");
    name.className = "name";
    name.textContent = p.full;
    const account = document.createElement("span");
    account.className = "account muted";
    account.textContent = p.name;
    b.append(avatar(p, false), name, account);
    b.addEventListener("click", () => choose(p));
    return b;
  }));
  $("hint").textContent = people.length ? "Elige quién eres." : "No hay nadie con cuenta en este equipo.";
  // N14.2: nobody yet, the first boot: the first person's account, here.
  const first = !people.length;
  if ($("first").hidden === first) {
    $("first").hidden = !first;
    $("people").hidden = first;
    $("hint").hidden = first;
    if (first) $("first-full").focus({ preventScroll: true });
  }
  if (first || chosen) return;
  const again = buttons().find((b) => b.dataset.name === focused) || buttons()[0];
  again?.focus({ preventScroll: true });
}

async function load() {
  try {
    const r = await fetch("/greeter/people", { cache: "no-store" });
    if (!r.ok) return;
    const got = (await r.json()).people || [];
    const said = JSON.stringify(got);
    if (said === shownList) return;
    shownList = said;
    people = got;
    render();
  } catch { /* the server is starting, or going */ }
}

function choose(p) {
  chosen = p;
  $("people").hidden = true;
  $("hint").hidden = true;
  $("enter").hidden = false;
  $("who-avatar").replaceWith(Object.assign(avatar(p, true), { id: "who-avatar" }));
  $("who-name").textContent = p.full;
  $("who-account").textContent = p.name;
  $("said").textContent = "";
  $("password").value = "";
  $("password").disabled = false;
  $("password").focus();
}

function back() {
  if (busy) return;
  const was = chosen?.name;
  chosen = null;
  $("enter").hidden = true;
  $("people").hidden = false;
  $("hint").hidden = false;
  (buttons().find((b) => b.dataset.name === was) || buttons()[0])?.focus({ preventScroll: true });
}

async function enter(e) {
  e.preventDefault();
  if (busy || !chosen) return;
  const password = $("password").value;
  if (!password) return;
  busy = true;
  $("password").disabled = true;
  $("said").textContent = "Comprobando…";
  $("said").classList.remove("wrong");
  let status = 0;
  try {
    const r = await fetch("/greeter/login", { method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ user: chosen.name, password }) });
    status = r.status;
  } catch { /* no answer */ }
  if (status === 200) {
    // helix-session takes the screen to this person's desktop.
    $("said").textContent = "Entrando…";
    return;
  }
  busy = false;
  $("password").value = "";
  $("password").disabled = false;
  $("said").textContent = status === 403 ? "Contraseña incorrecta" : "No he podido hablar con el gestor de sesiones.";
  $("said").classList.add("wrong");
  $("password").focus();
}

// --- N14.2: the first person ---------------------------------------------------------------------
// The kernel's rules (accounts_text.rs): an account name of 1 to 31 of a-z, 0-9, - and _, starting
// with a letter; a full name of 1 to 64 characters without ':' or ','; a password of 4 to 128.
const NAME = /^[a-z][a-z0-9_-]{0,30}$/;
let nameTouched = false;

/** "Ana María Pérez" → "ana": the first word, without accents, as an account name. */
function suggested(full) {
  const word = full.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().trim().split(/\s+/)[0] || "";
  return word.replace(/[^a-z0-9_-]/g, "").replace(/^[^a-z]+/, "").slice(0, 31);
}

async function makeFirst(e) {
  e.preventDefault();
  if (busy) return;
  const full = $("first-full").value.trim();
  const name = $("first-name").value.trim();
  const password = $("first-password").value;
  const say = (text, wrong = true) => {
    $("first-said").textContent = text;
    $("first-said").classList.toggle("wrong", wrong);
  };
  if (!full || full.length > 64 || /[:,]/.test(full)) return say("Escribe tu nombre (sin «:» ni «,»).");
  if (!NAME.test(name)) return say("El nombre de la cuenta: minúsculas, números, - o _, empezando por una letra.");
  if (password.length < 4 || password.length > 128) return say("La contraseña: de 4 a 128 caracteres.");
  if (password !== $("first-again").value) return say("Las dos contraseñas no coinciden.");
  busy = true;
  say("Creando tu cuenta…", false);
  let status = 0;
  try {
    const r = await fetch("/greeter/first", { method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name, full, password }) });
    status = r.status;
  } catch { /* no answer */ }
  if (status === 200) {
    // helix-session takes the screen to this person's desktop.
    say("Entrando…", false);
    return;
  }
  busy = false;
  if (status === 409) {
    say("Ya hay alguien con cuenta en este equipo.");
    shownList = "";
    load();
    return;
  }
  say(status === 400 ? "Revisa los datos: el equipo no los ha aceptado." : "No he podido crear la cuenta.");
}

$("first-full").addEventListener("input", () => {
  if (!nameTouched) $("first-name").value = suggested($("first-full").value);
});
$("first-name").addEventListener("input", () => { nameTouched = true; });
$("first").addEventListener("submit", makeFirst);

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && chosen) {
    e.preventDefault();
    back();
    return;
  }
  if (chosen) return;
  const all = buttons();
  const at = all.indexOf(document.activeElement);
  const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
  if (step && all.length) {
    e.preventDefault();
    all[(Math.max(at, 0) + step + all.length) % all.length].focus();
  }
});

$("logo").append(icon("helix", 40));
$("enter").addEventListener("submit", enter);
$("back").addEventListener("click", back);
load();
setInterval(load, 5000);
