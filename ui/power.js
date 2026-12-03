// ampliacion.md, S2: powering off and restarting from the start menu, each with its confirmation.
// The shell can only ask: the shell server passes it on to helix-launch (E1), which stops every
// service and then powers the machine off or restarts it (on Hélix Live, to a root unit).
//
// The menu's entries are `powerItems`, in order. L1 adds its own («Cerrar sesión», «Bloquear»)
// with `addPowerItem` before the menu is drawn, or `drawPowerMenu` again after.
import { icon } from "./icons.js";

const $ = (id) => document.getElementById(id);
let tools = null; // {el, notify, closeStart}

export const powerItems = [
  { id: "reboot", label: "Reiniciar", icon: "helix", run: () => askPower("reboot") },
  { id: "poweroff", label: "Apagar", icon: "power", run: () => askPower("poweroff") },
];

/** Another entry of the menu (L1: logging out, locking), before the first whose id is `before`. */
export function addPowerItem(item, before) {
  const at = powerItems.findIndex((i) => i.id === before);
  powerItems.splice(at < 0 ? powerItems.length : at, 0, item);
  if (tools) drawPowerMenu();
}

export function drawPowerMenu() {
  const { el } = tools;
  $("power-menu").replaceChildren(...powerItems.map((item) => el("button", {
    class: "power-item", type: "button", "data-power": item.id, on: { click: () => item.run() } },
  icon(item.icon, 16), el("span", { text: item.label }))));
}

export function initPower(t) {
  tools = t;
  drawPowerMenu();
}

/** «¿Apagar el equipo?»: nothing happens until it is confirmed. */
export function askPower(action) {
  const { el, closeStart } = tools;
  const word = action === "reboot" ? "Reiniciar" : "Apagar";
  closeStart();
  $("dialog").replaceChildren(el("div", { class: "dialog-box", role: "dialog", "aria-label": `${word} el equipo` },
    el("h2", { text: `¿${word} el equipo?` }),
    el("p", { text: action === "reboot"
      ? "Se cierran los programas y el equipo vuelve a arrancar. Lo que tengas abierto en el escritorio ya está guardado en el disco."
      : "Se cierran los programas y el equipo se apaga. Lo que tengas abierto en el escritorio ya está guardado en el disco." }),
    el("div", { class: "row" },
      el("button", { class: "btn", type: "button", text: "Cancelar", on: { click: () => { $("dialog").hidden = true; } } }),
      el("button", { class: "btn primary", type: "button", "data-confirm": action, text: word,
        on: { click: () => { $("dialog").hidden = true; power(action); } } }))));
  $("dialog").hidden = false;
  // The person chose it from the menu: Enter confirms it, as a system's own dialog (N14.8).
  $("dialog").querySelector("[data-confirm]")?.focus();
}

async function power(action) {
  let r = null;
  try {
    r = await fetch("/power", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ action }) });
  } catch { /* no server */ }
  if (!r?.ok) {
    tools.notify({ title: action === "reboot" ? "Reiniciar" : "Apagar",
      text: r?.status === 501 ? "Este escritorio corre en un navegador, fuera de un equipo Hélix: aquí no hay nada que apagar."
        : "No he podido pedírselo al equipo." });
    return;
  }
  $("lock-time").textContent = action === "reboot" ? "Reiniciando…" : "Apagando…";
  $("lock-date").textContent = "Hasta ahora.";
  $("lock").hidden = false;
}
