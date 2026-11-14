// F1 (docs/ampliacion.md): the image viewer. It shows an image of the person's files (png, jpg,
// gif, webp and svg, from /files/raw, which the page's CSP lets in as 'self'), fitted to the
// window or at its own size, and goes to the one before and after it in its folder.
import { files, realFiles, why } from "./files.js";
import { icon } from "./icons.js";

export function viewerApp() {
  return {
    name: "Visor de imágenes", icon: "image", aliases: ["visor", "visor de imagenes", "imagenes", "fotos"],
    purpose: "Ver las imágenes de tus carpetas.",
    responsible: "Hélix", caps: ["leer tus imágenes"],
    mount(body, sys, arg) {
      const { el } = sys;
      const btn = (text, onClick, label) => el("button", { class: "btn", type: "button", text, ...(label ? { "aria-label": label } : {}), on: { click: onClick } });
      if (!realFiles() || !arg?.path) {
        body.replaceChildren(el("div", { class: "empty-state" }, icon("image", 48), el("h2", { text: "Ninguna imagen abierta" }),
          el("p", { text: realFiles() ? "Abre una imagen desde Archivos: doble clic en ella." : "Este escritorio usa los archivos de prueba, que no tienen imágenes." })));
        return null;
      }
      let path = arg.path;
      let siblings = [path.at(-1)];
      let fit = true;
      const img = el("img", { class: "viewer-image fit", alt: "" });
      const stage = el("div", { class: "viewer-stage" }, img);
      const title = el("span", { class: "viewer-name" });
      const count = el("span", { class: "muted" });
      const problem = el("p", { class: "muted", role: "status" });
      const counted = () => {
        const i = siblings.indexOf(path.at(-1));
        count.textContent = siblings.length > 1 && i >= 0 ? `${i + 1} de ${siblings.length}` : "";
      };
      const show = () => {
        problem.textContent = "";
        img.hidden = false;
        img.src = files.rawUrl(path);
        img.alt = path.at(-1);
        title.textContent = path.at(-1);
        counted();
        img.classList.toggle("fit", fit);
      };
      const step = (d) => {
        const i = siblings.indexOf(path.at(-1));
        if (siblings.length < 2 || i < 0) return;
        path = [...path.slice(0, -1), siblings[(i + d + siblings.length) % siblings.length]];
        show();
      };
      img.addEventListener("error", () => { img.hidden = true; problem.textContent = "No se puede mostrar esta imagen."; });
      const zoom = btn("Tamaño real", () => { fit = !fit; zoom.textContent = fit ? "Tamaño real" : "Ajustar a la ventana"; show(); });
      const root = el("div", { class: "viewer", tabindex: "0" },
        el("div", { class: "toolbar" }, btn("‹", () => step(-1), "Anterior"), btn("›", () => step(1), "Siguiente"), title, count,
          el("span", { class: "spacer" }), zoom),
        stage, problem);
      root.addEventListener("keydown", (e) => {
        if (e.key === "ArrowLeft") step(-1);
        if (e.key === "ArrowRight") step(1);
      });
      body.replaceChildren(root);
      show();
      setTimeout(() => root.focus({ preventScroll: true }), 0);
      files.list(path.slice(0, -1)).then((res) => {
        if (!res.ok) { problem.textContent = why(res); return; }
        siblings = res.data.entries.filter((e) => e.kind === "image" && !e.hidden).map((e) => e.name).sort((a, b) => a.localeCompare(b, "es"));
        counted();
      });
      return null;
    },
  };
}
