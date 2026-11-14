// Ajustes › Personas (docs/ampliacion.md, U2): who you are and who else has an account here;
// changing your own password (the shell server writes the current one and the new one to
// /dev/helix/passwd, as you: the kernel checks it, and says EACCES after 2 s if it is wrong);
// and proposing a new person (an `account` proposal in /dev/helix/proposals: it exists only once
// the person at the keyboard approves it with Ctrl+Alt+H, where they type its password, which no
// program sees). Off Hélix's own kernel there are no accounts to change, and the page says so.

async function getPeople() {
  try {
    const r = await fetch("/people", { cache: "no-store" });
    return r.ok ? await r.json() : null;
  } catch {
    return null;
  }
}

async function post(url, body) {
  try {
    const r = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    return { status: r.status, data: await r.json().catch(() => ({})) };
  } catch {
    return { status: 0, data: {} };
  }
}

const NAME = /^[a-z][a-z0-9_-]{0,30}$/;

/** Draws the page in `main` (Ajustes' right side), with the desktop's `el` and `btn`. */
export function mountPeople(main, { el, btn }) {
  const box = el("div", { class: "setting" }, el("p", { class: "muted", text: "Leyendo las cuentas…" }));
  main.append(box);
  getPeople().then((s) => {
    if (!s?.available) {
      box.replaceChildren(el("h3", { text: "Personas" }),
        el("p", { class: "muted", text: "Las cuentas son las de un equipo Hélix con su propio núcleo. Este escritorio corre fuera de uno: aquí no hay ninguna que cambiar." }));
      return;
    }
    const avatar = (p) => {
      const a = el("span", { class: "avatar", "aria-hidden": "true", text: p.initial });
      a.style.background = p.color;
      return a;
    };
    const who = el("div", { class: "setting" }, el("h3", { text: "Tú" }),
      el("p", { text: `${s.me.full} · tu cuenta es «${s.me.name}»` }));
    const all = el("div", { class: "setting" }, el("h3", { text: "Personas de este equipo" }),
      el("ul", { class: "events" }, (s.people || []).map((p) => el("li", {}, avatar(p), el("span", { text: ` ${p.full} (${p.name})` })))));

    // Your password.
    const current = el("input", { class: "field", type: "password", autocomplete: "current-password", "aria-label": "Contraseña actual", placeholder: "Contraseña actual" });
    const fresh = el("input", { class: "field", type: "password", autocomplete: "new-password", "aria-label": "Contraseña nueva", placeholder: "Nueva (4 caracteres o más)" });
    const again = el("input", { class: "field", type: "password", autocomplete: "new-password", "aria-label": "Repite la nueva", placeholder: "Repite la nueva" });
    const said = el("p", { class: "muted", role: "status" });
    const words = { ok: "Hecho: desde ahora entras con la nueva.", wrong: "La contraseña actual no es esa.", short: "Tiene que tener de 4 a 128 caracteres.",
      nowhere: "Este equipo no tiene volumen de datos: no hay dónde guardarla.", bad: "Escribe la actual y la nueva.", down: "No he podido hablar con el equipo." };
    const change = async () => {
      if (fresh.value !== again.value) { said.textContent = "Las dos nuevas no son iguales."; return; }
      if (fresh.value.length < 4) { said.textContent = words.short; return; }
      said.textContent = "Comprobando…";
      const { data } = await post("/people/password", { current: current.value, new: fresh.value });
      said.textContent = words[data.result] || words.down;
      for (const i of [current, fresh, again]) i.value = "";
    };
    const password = el("div", { class: "setting" }, el("h3", { text: "Tu contraseña" }),
      el("p", { class: "muted", text: "Es la de tu cuenta: con ella entras y desbloqueas el escritorio. El equipo guarda solo una huella de ella." }),
      el("div", { class: "row" }, current, fresh, again, btn("Cambiar", change)), said);

    // A new person.
    const account = el("input", { class: "field", type: "text", maxlength: "31", "aria-label": "Nombre de la cuenta", placeholder: "cuenta (luis)" });
    const full = el("input", { class: "field", type: "text", maxlength: "64", "aria-label": "Nombre completo", placeholder: "Nombre completo" });
    const why = el("input", { class: "field", type: "text", maxlength: "200", "aria-label": "Por qué", placeholder: "Por qué" });
    const told = el("p", { class: "muted", role: "status" });
    const propose = async () => {
      if (!NAME.test(account.value)) { told.textContent = "La cuenta: letras minúsculas sin tildes, cifras, - o _, empezando por una letra."; return; }
      if (!full.value.trim() || /[:,]/.test(full.value)) { told.textContent = "El nombre completo, sin «:» ni comas."; return; }
      const { status, data } = await post("/people/propose", { name: account.value, full: full.value, why: why.value || "una persona nueva" });
      told.textContent = status === 200
        ? "Propuesta hecha. Existirá cuando la persona que está al teclado la apruebe con Ctrl+Alt+H: allí escribe su contraseña, que no ve ningún programa."
        : data.result === "taken" ? "Ya hay una cuenta con ese nombre." : data.result === "bad" ? "El equipo no acepta esa cuenta." : "No he podido hablar con el equipo.";
      if (status === 200) for (const i of [account, full, why]) i.value = "";
    };
    const someone = el("div", { class: "setting" }, el("h3", { text: "Una persona nueva" }),
      el("p", { class: "muted", text: "Cada persona tiene su cuenta, su casa y sus ficheros, que las demás no pueden ver." }),
      el("div", { class: "row" }, account, full, why, btn("Proponer", propose)), told);
    box.replaceWith(who, all, password, someone);
  });
}
