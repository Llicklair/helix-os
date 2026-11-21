// The desktop's lock (hito H1). The shell server keeps it: the password's derivation, and
// whether it is locked. While it is, the server answers nothing but the lock, so this page
// cannot show or change anything either; here is only the screen that asks for the
// password. Use of the desktop is told to the server (at most every 20 s), which locks it
// after a while without any; so does this page, at the same time.
//
// On Hélix's own kernel (docs/ampliacion.md, L1) the password is the account's: the server
// asks the kernel (`/lock` says `account`), and there is no password of the desktop. There this
// is also the person's session: `sessionInfo()` says who, and `logout()` ends it (Inicio's menu,
// and S2's power menu, use them).

const $ = (id) => document.getElementById(id);
let state = { has_password: false, locked: false, wait_s: 0, idle_s: 300 };
let lastUse = Date.now();
let lastTold = 0;
let onLocked = () => {};

async function post(url, body) {
  try {
    const r = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
    return { status: r.status, data: await r.json().catch(() => ({})) };
  } catch {
    return { status: 0, data: {} };
  }
}

export async function lockState() {
  try {
    const r = await fetch("/lock", { cache: "no-store" });
    if (r.ok) state = await r.json();
  } catch { /* no server: nothing to lock */ }
  return state;
}

/** Shows the lock screen and resolves once the right password is in (the page reloads then:
 *  everything it shows comes from the server again). */
function showLock(user) {
  $("lock").hidden = false;
  $("lock").classList.add("asking");
  $("lock-user").textContent = user || state.user || "";
  const tick = () => {
    const d = new Date();
    // On Hélix, the person's zone (S2), which the server says; else the page's own.
    let zone = state.timezone ? { timeZone: state.timezone } : {};
    try { d.toLocaleTimeString("es-ES", zone); } catch { zone = {}; }
    // ampliacion.md, Z1: put again only when it changes (each change paints the big clock again).
    const put = (id, text) => { if ($(id).textContent !== text) $(id).textContent = text; };
    put("lock-time", d.toLocaleTimeString("es-ES", { hour: "2-digit", minute: "2-digit", ...zone }));
    const date = d.toLocaleDateString("es-ES", { weekday: "long", day: "numeric", month: "long", ...zone });
    put("lock-date", date.charAt(0).toUpperCase() + date.slice(1));
  };
  tick();
  setInterval(tick, 10000);
  // Unlocked from elsewhere (another screen, or the password taken away): back to the desktop.
  setInterval(async () => {
    const s = await lockState();
    if (!s.locked) location.reload();
  }, 5000);
  const form = $("lock-form");
  const input = $("lock-password");
  const say = (text) => { $("lock-message").textContent = text; };
  form.hidden = false;
  say("");
  setTimeout(() => input.focus(), 0);
  form.onsubmit = async (e) => {
    e.preventDefault();
    const { status, data } = await post("/unlock", { password: input.value });
    input.value = "";
    if (status === 200) return location.reload();
    if (status === 429) say(`Espera ${Math.ceil(data.wait_s)} s antes de volver a probar.`);
    else if (status === 403) say(data.wait_s ? `Contraseña incorrecta. Espera ${Math.ceil(data.wait_s)} s.` : "Contraseña incorrecta.");
    else say("No he podido hablar con el equipo.");
    input.focus();
  };
}

/** At start: if the desktop is locked, the lock screen, and nothing else loads. */
export async function startLocked(user) {
  await lockState();
  if (state.locked) {
    showLock(user);
    return true;
  }
  return false;
}

/** Locks now (from the menu, Super+L, or after a while without use). Without a password
 *  there is nothing to lock with: says false. */
export async function lockNow(user) {
  await lockState();
  if (!state.has_password) return false;
  await onLocked(); // the desktop saves what is pending first
  const { status } = await post("/lock");
  if (status !== 200) return false;
  showLock(user);
  return true;
}

/** The server says it is locked (it locks itself after a while without use): the page
 *  shows it too. */
export function lockedByServer(user) {
  if (!$("lock").classList.contains("asking")) showLock(user);
}

/** Tells the server the desktop is being used, and locks it after `idle_s` without use. */
export function watchUse(getUser, beforeLock) {
  onLocked = beforeLock;
  const used = () => {
    lastUse = Date.now();
    if (Date.now() - lastTold > 20000) {
      lastTold = Date.now();
      post("/activity");
    }
  };
  for (const ev of ["pointerdown", "keydown", "wheel"]) document.addEventListener(ev, used, { capture: true, passive: true });
  setInterval(async () => {
    if ($("lock").classList.contains("asking") || !state.has_password) return;
    if (Date.now() - lastUse > state.idle_s * 1000) lockNow(getUser());
  }, 5000);
  used();
}

/** The password: set, changed or removed (`password` null). Changing or removing it needs
 *  the current one. Says "ok", "wrong", "short" or "down". */
export async function setPassword(current, password) {
  const { status, data } = await post("/password", { current, password });
  if (status === 200) {
    await lockState();
    return "ok";
  }
  return data.result || "down";
}

export const hasPassword = () => state.has_password;

/** L1: the lock is the account's (Hélix's own kernel): the desktop has no password of its own. */
export const accountLock = () => !!state.account;

let session = null;

/** L1: who this session is, on Hélix's own kernel ({name, full, uid, helix, can_logout}); null
 *  where the server does not say (the prototype in a browser). */
export async function sessionInfo() {
  try {
    const r = await fetch("/session", { cache: "no-store" });
    if (r.ok) session = await r.json();
  } catch { /* no server */ }
  return session;
}

/** L1: ends this person's session: everything of theirs ends, and the greeter comes back. Says
 *  whether the server took it. */
export async function logout() {
  const { status } = await post("/session/logout");
  return status === 200;
}
