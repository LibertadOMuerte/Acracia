// Ruta de señal en la pantallita LCD: calidad (Bit-perfect, Procesada,
// Lossy, Sistema, Sin DAC; manda la peor etapa) y el esquema por zonas
// ARCHIVO / ESTE PC / DAC, con el camino directo arriba y, si algo modifica
// el audio, un rodeo por debajo. Debajo, la curva de la EQ que suena.
"use strict";

const Q_NOMBRE = { bp: "Bit-perfect", enh: "Procesada", los: "Lossy", sys: "Sistema", err: "Sin DAC" };
const Q_RANGO = { bp: 0, enh: 1, los: 2, sys: 3, err: 4 }; // de mejor a peor
// Qué quiere decir cada calidad, en una frase (junto a la LCD de la ruta).
const Q_DICE = {
  bp: "Llega al DAC idéntico al archivo.",
  enh: "Se aplica DSP a 64 bits (EQ, volumen o formato).",
  los: "El archivo ya viene comprimido con pérdida.",
  sys: "Pasa por el mezclador de Windows.",
  err: "El DAC no responde.",
};

// ¿Es con pérdida lo que suena? Por la pista de la biblioteca o, si llega
// por UPnP, por lo que dice el decodificador.
function rutaConPerdida(r) {
  const pista = estado && estado.ruta ? pistaPorRuta(estado.ruta) : null;
  if (pista) return calidadArchivo(pista) === "q-lossy";
  if (r && r.calidad === "DIRECTA") return true;
  const dec = r && r.pasos ? r.pasos.find((p) => p.etapa === "DECODIFICADOR") : null;
  return !!(dec && /flotante/i.test(dec.detalle));
}

const corto = (t, n = 8) => String(t || "").trim().split(/[\s(—-]+/)[0].toUpperCase().slice(0, n) || "DAC";
const KHZ = (d) => { const k = String(d || "").match(/([\d.,]+)\s*kHz/i); return k ? k[1].replace(",", ".") : ""; };

// Etapas del esquema: q (calidad), z (zona: arc, det, pc, dac), c (rótulo
// corto del bloque), n (nombre), v (detalle) e i (explicación al tocarlo).
function etapasRuta(e, r) {
  const st = [];
  const sinDac = e && e.dac === "perdido";
  const sistema = document.body.classList.contains("modo-sistema");
  const los = rutaConPerdida(r);
  const pasos = (r && r.pasos) || [];
  const dec = pasos.find((p) => p.etapa === "DECODIFICADOR");
  const origen = pasos.find((p) => p.etapa === "ORIGEN");
  const pista = estado && estado.ruta ? pistaPorRuta(estado.ruta) : null;
  st.push({
    q: los ? "los" : "bp", z: "arc", c: corto(pista ? nombreFormato(pista) : origen && origen.detalle, 5), n: "Fuente",
    v: origen ? origen.detalle : "", i: (los ? "Archivo con pérdida: le falta información que ya no se recupera. " : "El archivo tal cual, sin pérdida. ") + (dec ? dec.detalle + "." : ""),
  });
  let salida = null;
  for (const p of pasos) {
    const d = p.detalle || "";
    switch (p.etapa) {
      case "ORIGEN": case "DECODIFICADOR": case "DAC": break;
      case "ATENUACIÓN": st.push({ q: "enh", z: "det", c: "ATN", n: "Atenuación", v: d, i: "Baja el volumen lo justo para que el pico no pase de 0 dBFS. Nunca recorta." }); break;
      case "PEQ": st.push({ q: "enh", z: "det", c: "PEQ", n: "PEQ", v: d, i: "Ecualizador paramétrico a 64 bits. No recorta ni pierde resolución." }); break;
      case "COMPARACIÓN A/B": st.push({ q: "enh", z: "det", c: "A/B", n: "Comparación A/B", v: d, i: "A y B suenan a la vez, al mismo volumen. El cambio es instantáneo." }); break;
      case "REMUESTREO": { const k = d.split("→")[1]; st.push({ q: "enh", z: "det", c: (KHZ(k) || "RS").replace(".1", "") + "K", n: "Remuestreo", v: d, i: "Frecuencia de salida fija: la pista se convierte con un filtro sinc de 64 bits." }); break; }
      case "SOBREMUESTREO": { const f = (e && e.sobremuestreo) || 0; st.push({ q: "enh", z: "det", c: f > 1 ? "×" + f : "SOBRE", n: "Sobremuestreo", v: d, i: "Sube la frecuencia solo para el PEQ, para que siga la curva exacta hasta 20 kHz. El DAC recibe su frecuencia de siempre." }); break; }
      case "VUELTA": { const k = d.split("→")[1]; st.push({ q: "enh", z: "det", c: (KHZ(k) || "RS").replace(".1", "") + "K", n: "Vuelta a la salida", v: d, i: "Vuelve a la frecuencia del DAC con el mismo filtro sinc de 64 bits." }); break; }
      case "SALIDA": salida = p; break;
      default: st.push({ q: "enh", z: "det", c: corto(p.etapa, 4), n: p.etapa, v: d, i: d });
    }
  }
  // Salida: exclusiva (el reproductor tiene el dispositivo para él solo) o
  // compartida (pasa por el mezclador de Windows y, en modo sistema, por APO).
  const sd = salida ? salida.detalle : "";
  const compartida = /compartid/i.test(sd) || sistema;
  if (compartida) {
    st.push({ q: "sys", z: "det", c: "MIX", n: "Mezclador de Windows", v: sd || "Salida compartida", i: "Windows lo mezcla con otros programas. Puede remuestrear y cambiar el volumen." });
    if (sistema && window.peqActivado && window.peqActivado()) st.push({ q: "enh", z: "det", c: "APO", n: "Equalizer APO", v: "Tu EQ como FIR · para todo Windows", i: "Tu EQ, aplicada por Equalizer APO a todo Windows." });
  } else if (salida) {
    const dither = /dither/i.test(sd);
    st.push({ q: dither ? "enh" : "bp", z: "pc", c: "PC", n: "Este PC", v: sd, i: /asio/i.test(sd) ? "ASIO: el audio va directo al driver del DAC, sin pasar por Windows." : "Exclusivo: Windows no mezcla ni remuestrea." + (dither ? " Dither TPDF a la resolución del DAC." : "") });
  }
  const vol = pasoVolumen();
  if (vol) st.push({ q: "bp", z: "dac", c: "VOL", n: "Volumen", v: vol.detalle, i: vol.clase === "vol-no" ? vol.detalle : "El volumen lo pone el DAC. Las muestras no se tocan." });
  const dacP = pasos.find((p) => p.etapa === "DAC");
  const peorPC = st.filter((x) => x.z !== "arc").reduce((w, x) => (Q_RANGO[x.q] > Q_RANGO[w] ? x.q : w), "bp");
  st.push(sinDac
    ? { q: "err", z: "dac", c: corto(dacP && dacP.detalle), n: dacP ? dacP.detalle : "DAC", v: "Desconectado", i: "El DAC no responde. La pista queda en pausa hasta que vuelva." }
    : { q: peorPC === "los" ? "enh" : peorPC, z: "dac", c: corto(dacP && dacP.detalle), n: "DAC", v: dacP ? dacP.detalle : "", i: "Lo que recibe el dispositivo." });
  return st;
}

function calidadRuta(st) {
  return st.reduce((w, x) => (Q_RANGO[x.q] > Q_RANGO[w] ? x.q : w), "bp");
}

// La calidad de lo que suena (para la pantallita LCD), o null si nada suena.
function calidadActual(e) {
  if (!e) return null;
  if (e.dac === "perdido") return "err";
  if (e.reproduccion === "detenido" || !e.ruta_senal) return null;
  return calidadRuta(etapasRuta(e, e.ruta_senal));
}

const NS_SVG = "http://www.w3.org/2000/svg";
function svgAdd(par, t, a, txt) {
  const el = document.createElementNS(NS_SVG, t);
  for (const k in a) el.setAttribute(k, a[k]);
  if (txt != null) el.textContent = txt;
  par.appendChild(el);
  return el;
}

function infoRuta(html, q) {
  const inf = $("spInfo");
  inf.hidden = false;
  inf.dataset.q = q;
  inf.innerHTML = html;
}

// Esquema: ARCHIVO (fuente) | ESTE PC (camino directo arriba; si algo modifica el audio, rodeo por debajo) | DAC (de derecha a izquierda)
function dibujarEsquema(st, rodeo, zonaDac, directo) {
  const svg = $("spMap");
  $("spInfo").hidden = true;
  svg.innerHTML = "<defs>" + ["enh", "los", "sys"].map((q) => `<pattern id="spT-${q}" width="5" height="5" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><rect width="1.7" height="5" class="pt-${q}"/></pattern>`).join("") + "</defs>";
  const add = (par, t, a, txt) => svgAdd(par, t, a, txt);
  const wire = (d, cls = "w") => add(svg, "path", { d, class: cls });
  const head = (x, y, dir) => add(svg, "path", { class: "hd", d: { r: `M${x} ${y}l-6 -3.5v7z`, l: `M${x} ${y}l6 -3.5v7z`, d: `M${x} ${y}l-3.5 -6h7z` }[dir] });
  const text = (x, y, s, a = {}) => add(svg, "text", { x, y, ...a }, s);
  const blk = (k, x, y, w, h = 24) => {
    const s = st[k], lab = s.c;
    const g = add(svg, "g", { class: `blk q-${s.q}`, "data-k": k, tabindex: 0, role: "button", "aria-label": `${s.n}: ${s.v}` });
    add(g, "rect", { class: "box", x, y, width: w, height: h });
    if (s.q === "enh" || s.q === "los" || s.q === "sys") add(g, "rect", { class: "lbg", x: x + w / 2 - lab.length * 3.4 - 3, y: y + h / 2 - 5.5, width: lab.length * 6.8 + 6, height: 11 });
    add(g, "text", { x: x + w / 2, y: y + h / 2 + 3, "text-anchor": "middle" }, lab);
    return g;
  };
  const idx = (z) => st.map((s, k) => (s.z === z ? k : -1)).filter((k) => k >= 0);
  const src = idx("arc"), det = idx("det"), out = idx("pc"), dac = idx("dac");
  const Y = 58, Yd = 100, Yb = 152, X = 296, fin = out.length ? 272 : X, H = 180;
  const banda = (y0, y1, n, cls) => { add(svg, "rect", { class: "band" + (cls ? " " + cls : ""), x: 0, y: y0, width: 330, height: y1 - y0 }); text(4, y0 + 13, n, { class: "zn" }); };
  banda(0, 38, "ARCHIVO"); banda(38, 126, "ESTE PC", "alt"); banda(126, H, zonaDac);
  add(svg, "path", { class: "sep", d: "M0 38H330M0 126H330" });
  const anchos = dac.map((k) => Math.max(48, st[k].c.length * 6.8 + 12));
  let x = 320;
  const xs = [];
  anchos.forEach((w) => { x -= w; xs.push(x); x -= 20; });
  const sx = 93;
  if (!det.length) {
    wire(`M${sx} 32V${Y}H${fin - 1}`);
    head(fin, Y, "r");
    if (st.every((s) => s.q === "bp" || s.q === "los")) text((sx + fin) / 2, Y - 5, st.some((s) => s.q === "los") ? "SIN PROCESAR" : "BIT-PERFECT", { "text-anchor": "middle" });
  } else {
    if (directo) { wire(`M${sx} ${Y}H${fin}`, "w dash"); text((sx + 256) / 2, Y - 5, directo, { "text-anchor": "middle", class: "soft" }); }
    const n = det.length, x0 = 104, w = Math.min(50, Math.floor((150 - 8 * (n - 1)) / n));
    wire(`M${sx} 32V${Yd}H${x0 - 1}`);
    head(x0, Yd, "r");
    det.forEach((k, j) => {
      const bx = x0 + j * (w + 8);
      blk(k, bx, Yd - 12, w);
      if (j < n - 1) { wire(`M${bx + w} ${Yd}H${bx + w + 7}`); head(bx + w + 8, Yd, "r"); }
    });
    const fx = x0 + n * w + (n - 1) * 8;
    if (out.length) { wire(`M${fx} ${Yd}H258V${Y}H${fin - 1}`); head(fin, Y, "r"); } else wire(`M${fx} ${Yd}H${X}`);
    text((x0 + fx) / 2, Yd + 22, rodeo, { "text-anchor": "middle" });
  }
  src.forEach((k) => blk(k, sx - 23, 8, 46));
  out.forEach((k) => blk(k, 272, Y - 12, 48));
  wire(`M${X} ${out.length ? Y + 12 : Yd}V${Yb - 13}`);
  head(X, Yb - 12, "d");
  dac.forEach((k, j) => {
    blk(k, xs[j], Yb - 12, anchos[j]);
    if (j < dac.length - 1) { wire(`M${xs[j]} ${Yb}H${xs[j + 1] + anchos[j + 1] + 1}`); head(xs[j + 1] + anchos[j + 1], Yb, "l"); }
    if (st[k].q === "err") text(xs[j] + anchos[j] / 2, Yb + 23, "SIN SEÑAL", { "text-anchor": "middle" });
  });
  const info = (k) => {
    svg.querySelectorAll(".blk").forEach((b) => b.classList.toggle("on", +b.dataset.k === k));
    $("spEq").querySelectorAll(".mk").forEach((m) => m.classList.remove("on"));
    infoRuta(`<b>${esc(st[k].n)}${st[k].v ? " · " + esc(st[k].v) : ""}</b>${esc(st[k].i)}`, st[k].q);
  };
  svg.onclick = (ev) => { const b = ev.target.closest(".blk"); if (b) info(+b.dataset.k); };
  svg.onkeydown = (ev) => { const b = ev.target.closest(".blk"); if (b && (ev.key === "Enter" || ev.key === " ")) { ev.preventDefault(); info(+b.dataset.k); } };
}

// Curva de la EQ que suena: la respuesta que calcula el motor, una marca por
// banda (hueca si está apagada) y, a la derecha, perfil, bandas y preamp.
function dibujarCurvaEq(sistema) {
  const svg = $("spEq");
  const eq = window.peqResumen ? window.peqResumen() : null;
  const activa = !!(eq && eq.activado && eq.frecuencias && eq.frecuencias.length);
  svg.toggleAttribute("hidden", !activa);
  $("spEqSec").hidden = !activa;
  if (!activa) return;
  const add = (par, t, a, txt) => svgAdd(par, t, a, txt);
  svg.innerHTML = '<defs><pattern id="spT-eq" width="4" height="4" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><rect width="1.4" height="4" class="pt-eq"/></pattern></defs>';
  const X0 = 4, X1 = 236, Y0 = 6, Y1 = 50, R = 8;
  const fx = (f) => X0 + (Math.log10(f) - Math.log10(20)) / 3 * (X1 - X0);
  const gy = (g) => (Y0 + Y1) / 2 - Math.max(-R, Math.min(R, g)) / R * (Y1 - Y0) / 2;
  const fr = eq.frecuencias, db = eq.total_db;
  const en = (f) => {
    let i = fr.findIndex((x) => x >= f);
    if (i <= 0) return db[Math.max(0, i)] || 0;
    const t = (Math.log(f) - Math.log(fr[i - 1])) / (Math.log(fr[i]) - Math.log(fr[i - 1]));
    return db[i - 1] + (db[i] - db[i - 1]) * t;
  };
  [100, 1000, 10000].forEach((f) => add(svg, "path", { class: "grid", d: `M${fx(f)} ${Y0}V${Y1}` }));
  add(svg, "path", { class: "cero", d: `M${X0} ${gy(0)}H${X1}` });
  [[20, "20 HZ"], [100, "100"], [1000, "1K"], [10000, "10K"]].forEach(([f, l], j) => add(svg, "text", { x: fx(f), y: 61, "text-anchor": j === 0 ? "start" : "middle" }, l));
  add(svg, "text", { x: X0, y: Y0 + 1 }, "+" + R);
  add(svg, "text", { x: X0, y: Y1 + 1 }, "−" + R);
  const pts = [];
  for (let i = 0; i <= 140; i++) { const f = 20 * Math.pow(1000, i / 140); pts.push([fx(f), gy(en(f))]); }
  const linea = pts.map((p, i) => (i ? "L" : "M") + p[0].toFixed(1) + " " + p[1].toFixed(1)).join("");
  add(svg, "path", { class: "area", d: linea + `L${X1} ${gy(0)}L${X0} ${gy(0)}Z` });
  add(svg, "path", { class: "curva", d: linea });
  const TIPO = { PK: "Campana", LSQ: "Graves", HSQ: "Agudos" };
  const fmt = (n) => String(n).replace(".", ",").replace("-", "−");
  eq.bandas.forEach((b, k) => {
    const f = Math.min(20000, Math.max(20, b.frecuencia));
    const x = fx(f), y = gy(b.activa ? en(f) : 0), arriba = !b.activa || b.ganancia_db >= 0;
    const g = add(svg, "g", { class: "mk" + (b.activa ? "" : " off"), "data-b": k, tabindex: 0, role: "button", "aria-label": `Banda ${k + 1}: ${TIPO[b.tipo] || b.tipo} ${Math.round(b.frecuencia)} Hz` });
    add(g, "rect", { x: x - 2.5, y: y - 2.5, width: 5, height: 5 });
    add(g, "text", { x, y: arriba ? y - 5 : y + 10, "text-anchor": "middle" }, k + 1);
  });
  add(svg, "path", { class: "grid", d: "M244 4V58" });
  add(svg, "text", { x: 252, y: 14, class: "pn" }, String(eq.nombre || "Tu EQ").toUpperCase().slice(0, 14));
  const on = eq.bandas.filter((b) => b.activa).length;
  add(svg, "text", { x: 252, y: 29 }, sistema ? "EN EQUALIZER APO" : `${on} DE ${eq.bandas.length} BANDAS`);
  add(svg, "text", { x: 252, y: 43, class: "pv" }, `PRE ${fmt(eq.preamp_db.toFixed(1))} dB${eq.auto ? " AUTO" : ""}`);
  if (eq.grafica) add(svg, "text", { x: 252, y: 56 }, "+ CURVA GRÁFICA");
  const info = (k) => {
    const b = eq.bandas[k];
    svg.querySelectorAll(".mk").forEach((m) => m.classList.toggle("on", +m.dataset.b === k));
    $("spMap").querySelectorAll(".blk").forEach((m) => m.classList.remove("on"));
    const f = b.frecuencia >= 1000 ? fmt(+(b.frecuencia / 1000).toFixed(2)) + " kHz" : Math.round(b.frecuencia) + " Hz";
    infoRuta(`<b>Banda ${k + 1} · ${TIPO[b.tipo] || b.tipo}${b.activa ? "" : " · apagada"}</b>${f} · ${b.ganancia_db > 0 ? "+" : ""}${fmt(b.ganancia_db)} dB · Q ${fmt(b.q)}`, "enh");
  };
  svg.onclick = (ev) => { const m = ev.target.closest(".mk"); if (m) info(+m.dataset.b); };
  svg.onkeydown = (ev) => { const m = ev.target.closest(".mk"); if (m && (ev.key === "Enter" || ev.key === " ")) { ev.preventDefault(); info(+m.dataset.b); } };
}

// Pinta la ventanita de la ruta de señal. Solo se rehace si cambia algo, para
// no perder la etapa elegida ni la selección de texto.
let rutaClave = "";
function pintarRuta(r) {
  const e = estado;
  const pop = $("sigPop");
  if (!r && !(e && e.dac === "perdido")) {
    if (rutaClave === "") return;
    rutaClave = "";
    $("spName").textContent = "—";
    $("spDice").textContent = "";
    $("spEqSec").hidden = $("spNotasSec").hidden = true;
    delete pop.dataset.q;
    $("spMap").innerHTML = "";
    $("spEq").setAttribute("hidden", "");
    $("spKey").innerHTML = "";
    $("spInfo").hidden = true;
    $("comprobaciones").innerHTML = "";
    $("notas").innerHTML = "";
    $("spVacio").hidden = false;
    return;
  }
  $("spVacio").hidden = true;
  const st = etapasRuta(e, r);
  const peor = calidadRuta(st);
  const sistema = document.body.classList.contains("modo-sistema");
  const eq = window.peqResumen ? window.peqResumen() : null;
  // Cada comprobación: piloto y nombre (sin veredicto en palabras: lo dice el piloto); debajo, lectura a lectura (qué se mide, cuánto da y qué
  // significa). Sin lecturas, la línea de siempre.
  const htmlComp = ((r && r.comprobaciones) || [])
    .map((c) => {
      const lect = (c.lecturas || []).map((l) => `<dt>${esc(l.nombre)}</dt><dd class="v ${esc(l.resultado)}">${esc(l.valor)}</dd><dd class="n">${esc(l.nota)}</dd>`).join("");
      return `<li class="${esc(c.resultado)}"><div class="ch"><i class="led" aria-hidden="true"></i><span class="etapa">${esc(c.titulo)}</span></div>`
        + (lect ? `<dl class="lect">${lect}</dl>` : `<p class="detalle">${esc(c.detalle)}</p>`) + "</li>";
    })
    .join("");
  const htmlNotas = ((r && r.notas) || []).map((n) => `<li>${esc(n)}</li>`).join("");
  const clave = JSON.stringify(st) + htmlComp + htmlNotas + sistema + (eq ? JSON.stringify([eq.nombre, eq.activado, eq.preamp_db, eq.bandas, eq.total_db && eq.total_db.length]) : "");
  if (clave === rutaClave) return;
  rutaClave = clave;
  pop.dataset.q = peor;
  $("spName").textContent = Q_NOMBRE[peor];
  $("spDice").textContent = Q_DICE[peor] || "";
  const hay = (q) => st.some((x) => x.q === q);
  const det = st.some((x) => x.z === "det");
  const peqOn = !!(eq && eq.activado);
  // Solo hay un camino bit-perfect si basta con apagar el PEQ (no con la
  // frecuencia de salida fija ni en modo sistema).
  const fija = st.some((x) => x.n === "Remuestreo") || /fija/i.test(JSON.stringify((r && r.notas) || []));
  const directo = !sistema && !fija && !hay("sys") && peqOn ? (hay("los") ? "SIN PEQ" : "BIT-PERFECT SIN PEQ") : "";
  dibujarEsquema(st, sistema ? "MODO SISTEMA" : peqOn ? "CON PEQ" : hay("sys") ? "SALIDA COMPARTIDA" : "AJUSTE DE FORMATO", "DAC", directo);
  $("spKey").innerHTML = '<span><i></i>Intacto</span>' + (hay("enh") ? '<span class="k-enh"><i></i>Procesada</span>' : "") + (hay("los") ? '<span class="k-los"><i></i>Lossy</span>' : "")
    + (hay("sys") ? '<span class="k-sys"><i></i>Sistema</span>' : "") + (directo && det ? `<span class="k-dir"><i></i>${directo === "SIN PEQ" ? "Sin PEQ" : "Bit-perfect sin PEQ"}</span>` : "");
  dibujarCurvaEq(sistema);
  $("comprobaciones").innerHTML = htmlComp;
  $("notas").innerHTML = htmlNotas;
  $("spNotasSec").hidden = !htmlNotas;
}
