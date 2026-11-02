// Alarms and timers (hito H4). The shell server keeps them on this machine (/clock), and
// the shell itself watches them, not the Reloj app: they go off with the Reloj closed, and
// still after a reload or a reboot. An alarm goes off every day at its time (a minute late
// at most, if the page was reloading then); a timer, once, when its end comes, even if the
// page was not there to see it, and then it says so.

let data = { alarms: [], timers: [] };
let ring = () => {};
let changed = () => {};
let pending = null;

const day = (d) => `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`;
const id = () => Date.now().toString(36) + Math.random().toString(36).slice(2, 6);

/** Reads them, and from now on checks them every second; `onRing(title, text)` tells. */
export async function initClock(onRing) {
  ring = onRing;
  try {
    const r = await fetch("/clock", { cache: "no-store" });
    if (r.ok) {
      const v = await r.json();
      if (Array.isArray(v.alarms) && Array.isArray(v.timers)) data = v;
    }
  } catch { /* no server: they live in this page only */ }
  tick();
  setInterval(tick, 1000);
}

/** Written at once, as notifications are: changes of the same instant go as one write. */
function save() {
  changed();
  clearTimeout(pending);
  pending = setTimeout(() => {
    fetch("/clock", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(data) })
      .catch(() => { /* the next change tries again */ });
  }, 0);
}

function beep() {
  try {
    const ctx = new AudioContext();
    for (let i = 0; i < 3; i++) {
      const o = ctx.createOscillator();
      const g = ctx.createGain();
      o.frequency.value = 880;
      g.gain.value = 0.08;
      o.connect(g).connect(ctx.destination);
      o.start(ctx.currentTime + i * 0.4);
      o.stop(ctx.currentTime + i * 0.4 + 0.25);
    }
  } catch { /* no sound here: the notification still says it */ }
}

function tick() {
  const now = new Date();
  let dirty = false;
  for (const a of data.alarms) {
    if (!a.on) continue;
    const [h, m] = a.time.split(":").map(Number);
    const due = new Date(now);
    due.setHours(h, m, 0, 0);
    if (now >= due && now - due < 60_000 && a.last !== day(now)) {
      a.last = day(now);
      dirty = true;
      beep();
      ring(`Alarma · ${a.time}`, a.label || "Es la hora.");
    }
  }
  const done = data.timers.filter((t) => now.getTime() >= t.ends_ms);
  for (const t of done) {
    const late = Math.round((now.getTime() - t.ends_ms) / 1000);
    beep();
    ring(`Temporizador · ${t.label || "listo"}`,
      late > 5 ? `Terminó hace ${late >= 120 ? `${Math.round(late / 60)} min` : `${late} s`}, mientras el escritorio no estaba.` : "Ha terminado.");
  }
  if (done.length) {
    data.timers = data.timers.filter((t) => now.getTime() < t.ends_ms);
    dirty = true;
  }
  if (dirty) save();
  else changed();
}

export const clockData = () => data;
export const onClockChange = (fn) => { changed = fn; };

export function addAlarm(time, label) {
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(time) || data.alarms.length >= 100) return false;
  data.alarms.push({ id: id(), time, label: String(label || "").slice(0, 80), on: true, last: null });
  save();
  return true;
}

export function toggleAlarm(alarmId) {
  const a = data.alarms.find((x) => x.id === alarmId);
  if (a) { a.on = !a.on; save(); }
}

export function removeAlarm(alarmId) {
  data.alarms = data.alarms.filter((x) => x.id !== alarmId);
  save();
}

export function addTimer(secs, label) {
  if (!(secs > 0) || secs > 7 * 86400 || data.timers.length >= 100) return false;
  data.timers.push({ id: id(), secs, label: String(label || "").slice(0, 80), ends_ms: Date.now() + secs * 1000 });
  save();
  return true;
}

export function cancelTimer(timerId) {
  data.timers = data.timers.filter((x) => x.id !== timerId);
  save();
}
