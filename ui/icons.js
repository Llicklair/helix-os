// Stroke icons for the shell, drawn here (nothing is fetched): 24×24, currentColor.
const PATHS = {
  helix: ["M7 2C7 7 17 7 17 12S7 17 7 22", "M17 2C17 7 7 7 7 12S17 17 17 22", "M8.6 4.5h6.8", "M8.6 19.5h6.8", "M10.4 8h3.2", "M10.4 16h3.2"],
  folder: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"],
  file: ["M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z", "M14 3v5h5", "M9 13h6", "M9 17h6"],
  note: ["M5 4h14v16H5z", "M8 8h8", "M8 12h8", "M8 16h5"],
  globe: ["M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z", "M3 12h18", "M12 3c3 3 3 15 0 18", "M12 3c-3 3-3 15 0 18"],
  gear: ["M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z", "M19 12l2-1-1-3-2.2.3-1.3-1.3L16.8 5l-3-1-1 2h-1.6l-1-2-3 1 .3 2.2L6.2 8.5 4 8.2 3 11l2 1v0l-2 1 1 3 2.2-.3 1.3 1.3L7.2 19l3 1 1-2h1.6l1 2 3-1-.3-2.2 1.3-1.3 2.2.3 1-3z"],
  shield: ["M12 3l8 3v6c0 5-3.5 8-8 9c-4.5-1-8-4-8-9V6z", "M9 12l2 2 4-4"],
  shieldAlert: ["M12 3l8 3v6c0 5-3.5 8-8 9c-4.5-1-8-4-8-9V6z", "M12 8v5", "M12 16h.01"],
  trash: ["M4 7h16", "M9 7V4h6v3", "M6 7l1 13h10l1-13", "M10 11v6", "M14 11v6"],
  terminal: ["M3 5h18v14H3z", "M7 9l3 3-3 3", "M12 15h5"],
  activity: ["M3 12h4l3-7 4 14 3-7h4"],
  search: ["M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14z", "M20 20l-4-4"],
  wifiOff: ["M3 3l18 18", "M8.5 16.5a5 5 0 0 1 7 0", "M5 13a10 10 0 0 1 5-2.7", "M14 10.3A10 10 0 0 1 19 13", "M12 20h.01"],
  volume: ["M4 10h4l5-4v12l-5-4H4z", "M16 9a4 4 0 0 1 0 6", "M18.5 6.5a8 8 0 0 1 0 11"],
  // ampliacion.md, S2: the volume, low and silenced.
  volumeLow: ["M4 10h4l5-4v12l-5-4H4z", "M16 9a4 4 0 0 1 0 6"],
  volumeMute: ["M4 10h4l5-4v12l-5-4H4z", "M16 9.5l5 5", "M21 9.5l-5 5"],
  // ampliacion.md, R2: the wired network: connected, waiting for an address, the cable out, off,
  // and no card at all.
  lan: ["M9.5 3h5v4h-5z", "M3 16h5v4H3z", "M16 16h5v4h-5z", "M12 7v5", "M5.5 16v-4h13v4"],
  lanWait: ["M9.5 3h5v4h-5z", "M3 16h5v4H3z", "M16 16h5v4h-5z", "M12 9h.01", "M5.5 12h.01", "M12 12h.01", "M18.5 12h.01"],
  lanUnplugged: ["M7 2v3", "M11 2v3", "M5 5h8v3.5a4 4 0 0 1-8 0z", "M9 12.5v2.5", "M14 17h7v4h-7z", "M16.5 19h.01", "M18.5 19h.01"],
  lanOff: ["M9.5 3h5v4h-5z", "M3 16h5v4H3z", "M16 16h5v4h-5z", "M12 7v5", "M5.5 16v-4h13v4", "M3 3l18 18"],
  lanNone: ["M3 6h18v10H3z", "M6 16v3", "M10 16v3", "M14 16v3", "M7 9.5h4v3H7z", "M3 3l18 18"],
  bell: ["M6 16V11a6 6 0 1 1 12 0v5l2 2H4z", "M10 20a2 2 0 0 0 4 0"],
  power: ["M12 3v8", "M6.5 6.5a8 8 0 1 0 11 0"],
  lock: ["M6 11h12v9H6z", "M8.5 11V8a3.5 3.5 0 0 1 7 0v3"],
  user: ["M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8z", "M4 20c1.5-4 4.5-6 8-6s6.5 2 8 6"],
  close: ["M6 6l12 12", "M18 6L6 18"],
  minimize: ["M6 12h12"],
  maximize: ["M6 6h12v12H6z"],
  image: ["M4 5h16v14H4z", "M8 10a1.5 1.5 0 1 0 0-.01", "M4 17l5-5 4 4 2-2 5 5"],
  music: ["M9 18V6l10-2v12", "M9 18a2 2 0 1 1-4 0a2 2 0 1 1 4 0", "M19 16a2 2 0 1 1-4 0a2 2 0 1 1 4 0"],
  download: ["M12 4v11", "M7 10l5 5 5-5", "M5 20h14"],
  back: ["M15 6l-6 6 6 6"],
  plus: ["M12 5v14", "M5 12h14"],
  sparkle: ["M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8z", "M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8z"],
  info: ["M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z", "M12 11v5", "M12 7.5h.01"],
  calendar: ["M4 6h16v14H4z", "M4 10h16", "M8 3v4", "M16 3v4", "M8 14h.01", "M12 14h.01", "M16 14h.01"],
  clock: ["M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z", "M12 7v5l3 2"],
  calc: ["M6 3h12v18H6z", "M9 7h6", "M9 11h.01", "M12 11h.01", "M15 11h.01", "M9 14h.01", "M12 14h.01", "M15 14h.01", "M9 17h.01", "M12 17h.01", "M15 17h.01"],
};

const NS = "http://www.w3.org/2000/svg";

/** An icon by name, as an inline SVG element (decorative unless given a label). */
export function icon(name, size = 20, label) {
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.7");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  if (label) {
    svg.setAttribute("role", "img");
    svg.setAttribute("aria-label", label);
  } else svg.setAttribute("aria-hidden", "true");
  for (const d of PATHS[name] || PATHS.file) {
    const p = document.createElementNS(NS, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}
