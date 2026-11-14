// ampliacion.md, R2: the network in the tray and in Ajustes › Red. What the machine says comes
// from the shell server (GET /network, every 5 s), which reads what R1 gives any program. Turning
// it on or off is a proposal (POST /network), which only the person approves, at the person's
// console of the kernel (Ctrl+Alt+H): nothing in this page can.
import { icon } from "./icons.js";

const STATES = {
  none: { icon: "lanNone", label: "Red: sin tarjeta", say: "Este equipo no tiene tarjeta de red." },
  off: { icon: "lanOff", label: "Red apagada", say: "La red está apagada: Hélix no manda nada fuera de este equipo." },
  unplugged: { icon: "lanUnplugged", label: "Red: sin cable", say: "La red está encendida, pero no hay cable." },
  waiting: { icon: "lanWait", label: "Red: esperando dirección", say: "Hay cable: esperando a que la red le dé una dirección." },
  connected: { icon: "lan", label: "Red: conectada", say: "Conectada a la red." },
};
const POLL_MS = 5000;
const APPROVE = "Lo apruebas tú en la consola de la persona: pulsa Ctrl+Alt+H y luego A. Ningún programa puede aprobarlo por ti.";

let net = null;          // the last GET /network; null with no server to ask
let said = "";           // what the last press of the button gave
const panels = new Set(); // the panels shown, to draw again when it changes

/** The network now (a copy), or null if nobody said. */
export function network() { return net && { ...net }; }

export async function refreshNetwork() {
  try {
    const r = await fetch("/network", { cache: "no-store" });
    if (r.status === 423) return net; // locked: nothing changes until it is open again
    net = r.ok ? await r.json() : null;
  } catch { net = null; }
  drawTray();
  for (const p of [...panels]) {
    if (p.isConnected) p.draw();
    else panels.delete(p);
  }
  return net;
}

function stateOf(n) { return STATES[n?.state] ? n.state : "off"; }

function drawTray() {
  const button = document.getElementById("tray-net");
  if (!button) return;
  const s = stateOf(net);
  const label = s === "connected" && net.address ? `${STATES[s].label} (${net.address})` : STATES[s].label;
  // Drawn again only when it changes: nothing repaints every 5 s for nothing (N13's screenshots).
  const drawn = `${net ? s : "unknown"}|${label}`;
  if (button.dataset.drawn === drawn) return;
  button.dataset.drawn = drawn;
  button.replaceChildren(icon(STATES[s].icon, 18));
  button.dataset.state = net ? s : "unknown";
  button.className = "tray-btn" + (s === "connected" ? " ok" : s === "off" || s === "none" ? " off" : "");
  button.setAttribute("aria-label", label);
  button.title = net ? label : "Red apagada: Hélix no se conecta a nada sin que se lo pidas";
}

/** The tray's indicator: drawn now, asked every 5 s, and a press opens the panel. */
export function initNetwork(openPanel) {
  const button = document.getElementById("tray-net");
  drawTray();
  button.addEventListener("click", () => openPanel());
  refreshNetwork();
  setInterval(refreshNetwork, POLL_MS);
}

async function propose(on) {
  let r = null;
  try {
    r = await fetch("/network", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ on }) });
  } catch { /* no server */ }
  const body = r ? await r.json().catch(() => ({})) : {};
  if (r?.ok) {
    said = body.again ? `Ya estaba propuesto (propuesta ${body.proposal}). ${APPROVE}`
      : `Propuesto (propuesta ${body.proposal}). ${APPROVE}`;
  } else if (r?.status === 501) {
    said = "Aquí no se puede: este escritorio no corre sobre el núcleo de Hélix, que es quien guarda las propuestas.";
  } else {
    said = "No he podido hablar con el equipo.";
  }
  await refreshNetwork();
}

/** Ajustes › Red: how the network is, and the button to propose turning it on or off. */
export function networkPanel(el) {
  const box = el("div", { class: "net-panel" });
  box.draw = () => {
    const s = stateOf(net);
    const dash = (v) => (v === null || v === undefined || v === "" ? "—" : String(v));
    const row = (k, v) => [el("dt", { text: k }), el("dd", { text: dash(v) })];
    const cable = net?.cable === true ? "Conectado" : net?.cable === false ? "Sin cable" : null;
    const parts = [
      el("div", { class: "with-icon big net-state", "data-state": s }, icon(STATES[s].icon, 28),
        el("strong", { class: "net-say", text: STATES[s].say })),
    ];
    if (!net) {
      parts.push(el("p", { class: "muted", text: "No he podido preguntar al equipo por su red." }));
    } else if (s !== "none") {
      parts.push(el("dl", { class: "facts net-facts" },
        row("Tarjeta", net.name && net.mac ? `${net.name} · ${net.mac}` : net.name),
        row("Cable", cable),
        row("Dirección", net.address ? `${net.address}/${net.prefix}` : null),
        row("Router", net.router),
        row("DNS", (net.dns || []).join(", "))));
      const waiting = net.pending === "on" || net.pending === "off";
      const button = el("button", { class: "btn primary net-toggle", type: "button",
        text: waiting ? "Esperando tu aprobación…" : net.on ? "Apagar la red" : "Encender la red",
        on: { click: () => propose(!net.on) } });
      if (waiting || !net.can_propose) button.disabled = true;
      parts.push(el("div", { class: "row" }, button));
      parts.push(el("p", { class: "muted net-note", text: !net.can_propose
        ? "Aquí no se puede encender ni apagar: este escritorio no corre sobre el núcleo de Hélix, que es quien guarda las propuestas."
        : waiting ? `Has propuesto ${net.pending === "on" ? "encenderla" : "apagarla"}. ${APPROVE}`
          : `Encenderla o apagarla es una propuesta. ${APPROVE}` }));
    }
    if (said) parts.push(el("p", { class: "net-said", role: "status", text: said }));
    box.replaceChildren(...parts);
  };
  panels.add(box);
  box.draw();
  refreshNetwork();
  return box;
}
