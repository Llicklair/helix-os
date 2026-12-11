// The app «Instalar Hélix» (docs/ampliacion.md, I1): the disk, the first person's name and
// password, and then how it goes. The server (ui/serve_install.py) only passes the request to the
// installer, helix-install, which proposes it to the person: nothing is written until they approve
// it at their console (Ctrl+Alt+H). The password is in this page only while it is typed.

/** "Marcos Pérez" -> "marcos": a user name from a name, as a first guess. */
export function userFrom(name) {
  const first = name.trim().split(/\s+/)[0] || "";
  return first.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase()
    .replace(/[^a-z0-9_-]/g, "").replace(/^[0-9-]+/, "").slice(0, 32);
}

const FOUND = {
  empty: "vacío",
  helix: "tiene Hélix instalado",
  gpt: "tiene una tabla de particiones",
  helixfs: "tiene un volumen de Hélix",
  written: "se ha escrito en él",
  other: "tiene datos",
};

// Each step, the line of helix-install that starts it, and what the page says of it.
const STEPS = [
  ["I1 proposal", "Esperando a que lo apruebes"],
  ["I1 esp", "La partición de arranque"],
  ["I1 system", "El sistema sellado, copiado byte a byte"],
  ["I1 data", "El volumen de datos, con tu casa"],
  ["I1 verify", "Comprobando lo copiado"],
  ["I1 table", "La tabla de particiones"],
];

export function installApp(sys) {
  const { el } = sys;
  const size = (b) => b >= 1e9 ? `${(b / 1e9).toLocaleString("es-ES", { maximumFractionDigits: 1 })} GB` : `${Math.round(b / 1e6)} MB`;
  const json = async (url, body) => {
    try {
      const r = await fetch(url, body === undefined ? { cache: "no-store" }
        : { method: "POST", cache: "no-store", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
      return { ok: r.ok, data: await r.json() };
    } catch {
      return { ok: false, data: null };
    }
  };

  return {
    name: "Instalar Hélix", icon: "download", aliases: ["instalar", "instalador", "instalar helix", "instalacion", "disco"],
    purpose: "Instalar Hélix en un disco de este equipo: el sistema sellado y tu volumen de datos, para arrancar desde él.",
    responsible: "Hélix (helix-install)", caps: ["leer: la lista de discos", "proponer: instalar en un disco (lo apruebas tú)"],
    mount(body) {
      let progress = null;  // what GET /install/progress says, once it started

      const follow = async () => {
        if (!body.isConnected) return;
        const r = await json("/install/progress");
        if (r.data) progress = r.data;
        body.replaceChildren(steps());
        if (progress?.running) setTimeout(follow, 1000);
      };

      /** The form: the disk, the name, the user name and the password twice. */
      function form(list) {
        if (!list.available) return el("p", { class: "muted", text: list.why });
        const free = list.disks.filter((d) => d.role === "free");
        let chosen = (free.find((d) => d.found === "empty") || free[0])?.n ?? null;
        const warning = el("p", { class: "warn", style: "color: var(--watch)" });
        const message = el("p", { class: "warn", style: "color: var(--watch)", role: "status" });
        const pick = () => {
          const d = list.disks.find((x) => x.n === chosen);
          warning.textContent = d && d.found !== "empty"
            ? "Este disco no está vacío: se borrará todo lo que tiene. En tu consola tendrás que pulsar A dos veces." : "";
        };
        const name = el("input", { class: "field", type: "text", maxlength: "100", "aria-label": "Tu nombre", placeholder: "Tu nombre" });
        const user = el("input", { class: "field mono", type: "text", maxlength: "32", "aria-label": "Nombre de usuario", placeholder: "nombre de usuario" });
        const pass = el("input", { class: "field", type: "password", autocomplete: "new-password", "aria-label": "Contraseña", placeholder: "Contraseña" });
        const again = el("input", { class: "field", type: "password", autocomplete: "new-password", "aria-label": "Repite la contraseña", placeholder: "Repite la contraseña" });
        let typed = false;
        name.addEventListener("input", () => { if (!typed) user.value = userFrom(name.value); });
        user.addEventListener("input", () => { typed = true; });
        const button = el("button", { class: "btn primary", type: "button", text: "Instalar", disabled: chosen === null ? "" : null });
        button.addEventListener("click", async () => {
          const say = (text) => { message.textContent = text; };
          if (chosen === null) return say("Elige un disco.");
          if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(user.value)) return say("El nombre de usuario va en minúsculas, sin espacios ni acentos.");
          if (!pass.value) return say("Falta la contraseña.");
          if (pass.value !== again.value) return say("Las dos contraseñas no son iguales.");
          button.disabled = true;
          button.textContent = "Pidiéndolo…";
          const r = await json("/install", { disk: chosen, user: user.value, name: name.value.trim() || user.value, password: pass.value });
          pass.value = again.value = "";
          if (!r.ok) {
            button.disabled = false;
            button.textContent = "Instalar";
            return say(r.data?.error ? `No se puede: ${r.data.error}.` : "No se pudo pedir la instalación.");
          }
          progress = { running: true, lines: [] };
          follow();
        });
        pick();
        // The focus on «Tu nombre», as the greeter's form has it: the person types straight away.
        setTimeout(() => name.focus(), 0);
        return el("div", { class: "install" },
          el("h3", { text: "El disco" }),
          free.length ? null : el("p", { class: "muted", text: "No hay ningún disco libre: los que hay los usa el sistema que corre." }),
          el("ul", { class: "events" }, list.disks.map((d) => {
            const busy = d.role !== "free";
            return el("li", {}, el("label", { class: "with-icon" + (busy ? " muted" : "") },
              el("input", { type: "radio", name: "install-disk", value: String(d.n), disabled: busy ? "" : null,
                checked: d.n === chosen ? "" : null, on: { change: () => { chosen = d.n; button.disabled = false; pick(); } } }),
              el("span", { text: `Disco ${d.n} · ${d.model || "?"} · ${size(d.bytes)} · ${busy ? "lo usa el sistema que corre" : FOUND[d.found] || d.found}` })));
          })),
          warning,
          el("h3", { text: "La primera persona" }),
          el("div", { class: "row" }, name, user),
          el("div", { class: "row" }, pass, again),
          el("p", { class: "muted", text: "La contraseña la recibe el instalador, que solo guarda en el disco su huella (PBKDF2); no se escribe en ningún otro sitio." }),
          message,
          el("div", { class: "row" }, button),
          el("p", { class: "muted", text: "Nada se escribe hasta que lo apruebes en tu consola: Ctrl+Alt+H, y A para aprobar (R lo rechaza)." }));
      }

      /** How the installation goes: each step, the copy's bar, and how it ended. */
      function steps() {
        const lines = progress.lines || [];
        const reached = STEPS.reduce((at, [start], i) => lines.some((l) => l.startsWith(start)) ? i : at, -1);
        const approved = lines.includes("I1 approved");
        const copy = [...lines].reverse().find((l) => l.startsWith("I1 system "));
        const [copied, total] = copy ? copy.split(" ").slice(2).map(Number) : [0, 0];
        const ended = progress.done || progress.rejected || progress.error;
        const items = STEPS.map(([start, text], i) => {
          const state = progress.done || i < reached || (i === 0 && approved) ? "done"
            : i === reached && !ended ? "now" : "";
          const extra = start === "I1 system" && total ? ` (${Math.floor(100 * copied / total)} %)` : "";
          return el("li", { class: state }, el("span", { class: "n", text: String(i + 1) }), el("span", { text: text + extra }));
        });
        const waiting = reached === 0 && !approved && !ended;
        return el("div", { class: "install" },
          el("h3", { text: "Instalando Hélix" }),
          el("ol", { class: "steps" }, items),
          waiting ? el("p", { class: "warn", style: "color: var(--watch)", text: "Pulsa Ctrl+Alt+H para aprobarlo: tu consola enseña el disco, su modelo y su tamaño. A aprueba, R rechaza." }) : null,
          total ? el("progress", { max: String(total), value: String(copied) }) : null,
          progress.done ? el("p", { class: "ok", style: "color: var(--accent)", text: "Hecho. Apaga, quita el medio y arranca desde el disco." }) : null,
          progress.rejected ? el("p", { class: "warn", style: "color: var(--watch)", text: "No se ha instalado: la propuesta se rechazó, y el disco no ha cambiado." }) : null,
          progress.error ? el("p", { class: "warn", style: "color: var(--watch)", text: `No se ha podido instalar: ${progress.error}` }) : null,
          progress.running ? null : el("div", { class: "row" }, el("button", { class: "btn", type: "button", text: "Volver",
            on: { click: () => { progress = null; start(); } } })),
          el("details", {}, el("summary", { text: "Lo que dice el instalador" }), el("pre", { class: "mono", text: lines.join("\n") })));
      }

      async function start() {
        body.replaceChildren(el("p", { class: "muted", text: "Buscando los discos…" }));
        // An installation already under way (the window was closed and opened again) is followed.
        const now = await json("/install/progress");
        if (now.data?.running) {
          progress = now.data;
          return follow();
        }
        const r = await json("/install/disks");
        body.replaceChildren(form(r.data || { available: false, why: "No se pudo preguntar al escritorio por los discos.", disks: [] }));
      }

      start();
      return () => {};
    },
  };
}
