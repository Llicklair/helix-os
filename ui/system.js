// ampliacion.md, S2: «Acerca de» and the Monitor's words, from what the shell server reads of the
// machine (GET /system: /proc/cpuinfo, /proc/meminfo, /proc/uptime, the volumes, and on Hélix's own
// kernel /proc/helix and /etc/helix/version).
import { icon } from "./icons.js";

export const bytes = (b) => b >= 1e9 ? `${(b / 1e9).toLocaleString("es-ES", { maximumFractionDigits: 1 })} GB`
  : b >= 1e6 ? `${Math.round(b / 1e6)} MB` : `${Math.round(b / 1e3)} kB`;

export const duration = (s) => {
  const d = Math.floor(s / 86400), h = Math.floor(s % 86400 / 3600), m = Math.floor(s % 3600 / 60);
  return d ? `${d} d ${h} h` : h ? `${h} h ${String(m).padStart(2, "0")} min` : `${m} min`;
};

/** A process's state (proc(5)'s letter), in a word. */
export function stateWord(code) {
  return { R: "en marcha", S: "esperando", D: "esperando al disco", T: "parado", t: "parado", Z: "terminado", I: "inactivo", X: "terminado" }[code] || code || "—";
}

/** Ajustes › Acerca de: what Hélix is, and this machine. */
export function aboutPage(el) {
  const machine = el("div", { class: "setting" }, el("h3", { text: "Este equipo" }), el("p", { class: "muted", text: "Leyendo el equipo…" }));
  const said = el("p", { text: "El escritorio de Hélix." });
  const page = el("div", {},
    el("div", { class: "setting" }, el("div", { class: "about" }, icon("helix", 56),
      el("div", {}, el("h2", { text: "Hélix" }), said,
        el("p", { class: "muted", text: "Libre, sin telemetría, y la IA asiste pero no gobierna." })))),
    machine);
  (async () => {
    let s = null;
    try { const r = await fetch("/system", { cache: "no-store" }); s = r.ok ? await r.json() : null; } catch { /* no server */ }
    if (!s?.available) {
      said.textContent = "El escritorio de Hélix. Por debajo, hoy: el sistema inmune de la fase 1 sobre el núcleo Linux, mientras el núcleo propio de Hélix crece aparte.";
      machine.replaceChildren(el("h3", { text: "Este equipo" }), el("p", { class: "muted", text: "Este escritorio corre en un navegador, fuera de un equipo Hélix: no hay equipo que describir." }));
      return;
    }
    said.textContent = s.own
      ? "El escritorio de Hélix, sobre su propio núcleo: los programas de Ubuntu corren en su personalidad Linux, sin un núcleo Linux debajo."
      : "El escritorio de Hélix. Por debajo, hoy: el sistema inmune de la fase 1 sobre el núcleo Linux, mientras el núcleo propio de Hélix crece aparte.";
    const row = (k, v, cls) => [el("dt", { text: k }), el("dd", { text: v, class: cls })];
    // Hito J (Hélix Live): the version, its slot and how the last update went (helix-update-report).
    const h = s.helix;
    const live = h ? [row("Versión de Hélix", `${h.version} · ranura ${h.slot}`), row("Actualizaciones", h.update?.text ?? "", `update ${h.update?.state ?? ""}`)] : [];
    const own = s.own ? [row("Versión", s.version ? `commit ${s.version}` : "sin versión (el disco no la dice)", "about-version")] : [];
    // N20: Secure Boot, and whose key signed the kernel that runs.
    const sb = s.secure;
    const signed = sb?.signer && sb.signer !== "loader" ? `el cargador comprobó el núcleo, firmado por «${sb.signer}»` : "el núcleo va dentro del cargador";
    const secure = sb ? [row("Arranque verificado", sb.on ? `Activo: el firmware solo arranca lo firmado con sus claves, y ${signed}.` : "Apagado: el firmware no comprueba lo que arranca.", `about-secure ${sb.on ? "on" : "off"}`)] : [];
    const volumes = (s.volumes || []).map((v) => row(`${v.name} (${v.path})`, `${bytes(v.total)} · ${bytes(v.free)} libres`, "about-volume"));
    machine.replaceChildren(el("h3", { text: "Este equipo" }), el("dl", { class: "facts" },
      row("Nombre", s.hostname), row("Sistema", s.system), ...own, ...live, ...secure, row("Núcleo", s.machine ? `${s.kernel} (${s.machine})` : s.kernel),
      row("Procesador", `${s.cpu} · ${s.cpus} ${s.cpus === 1 ? "núcleo" : "núcleos"}`, "about-cpu"),
      row("Memoria", `${bytes(s.memory_total)} · ${bytes(s.memory_available)} libres`, "about-memory"),
      ...(volumes.length ? volumes : [row("Disco", `${bytes(s.disk_total)} · ${bytes(s.disk_free)} libres`)]),
      row("Encendido desde hace", duration(s.uptime_s))));
  })();
  return page;
}
