// Ruta de señal: calidad (Bit-perfect, Procesada, Con pérdida, Sistema, Sin
// DAC; manda la peor etapa) y el camino del archivo al DAC. Se pinta con la
// letra de la ficha de la señal bajo las teclas (BIOS): la calidad tras los
// puntos guía, cada etapa como una ficha unida a la siguiente por flechas que
// corren, la EQ que suena y, plegadas, las comprobaciones y las notas. Las
// explicaciones no se ven hasta que tocas una ficha o una banda. La de una etapa
// que depende de un ajuste lleva un atajo a ese ajuste.
"use strict";

const Q_NOMBRE = { bp: "Bit-perfect", enh: "Procesada", los: "Con pérdida", sys: "Sistema", err: "Sin DAC" };
// Letras de los rótulos cortos de las fichas.
const LETRAS_ROTULO = Object.freeze({ dac: 8, fuente: 5, etapa: 4 });
// Flechas entre dos fichas: una tira larga que corre dentro de su hueco (como la de la ficha de la señal).
const FLECHAS_POR_TIRA = 60;
const FLECHAS_TIRA = "› ".repeat(FLECHAS_POR_TIRA);
// Curva de la EQ que suena (#spEq, viewBox 330 × 66), a todo lo ancho: sin cifras de ganancia, solo la forma.
const CURVA_EQ = Object.freeze({
  X0: 2, X1: 328, Y0: 4, Y1: 52,
  RANGO_DB: 8,                               // ±8 dB de arriba abajo
  F_MIN_HZ: curvasEq.F_MIN_HZ, F_MAX_HZ: curvasEq.F_MAX_HZ,
  PUNTOS: 160,
  ROTULOS: [[100, "100"], [1000, "1K"], [10000, "10K"]],
  ROTULOS_Y: 63,
  MARCA_LADO: 4,
  TRAMA_PASO: 4, TRAMA_RAYA: 1.4, TRAMA_GRADOS: 45,
});
const Q_RANGO = { bp: 0, enh: 1, los: 2, sys: 3, err: 4 }; // de mejor a peor
// Por debajo de este factor no hay sobremuestreo (×1 = la frecuencia de siempre).
const SIN_SOBREMUESTREO = 1;

// El ajuste del que depende cada etapa: al tocar su ficha, la explicación lleva un atajo que lo abre y lo señala. Una
// etapa apagada que sonaría al encenderla va en la vía del bit-perfect, atenuada (no toca la señal), con su atajo. Lo
// que no depende de un ajuste (la atenuación, que evita los recortes; el volumen; el DAC) no lleva.
const EN_OPCIONES = "Cambiar en Opciones", EN_EQ = "Cambiar en el ecualizador";
const AJUSTES = Object.freeze({
  sobremuestreo: { atajo: EN_OPCIONES, abrir: () => window.opcionesIrA("sobremuestreo") },
  frecuencia: { atajo: EN_OPCIONES, abrir: () => window.opcionesIrA("frecuencia-fija") },
  bits: { atajo: EN_OPCIONES, abrir: () => window.opcionesIrA("resolucion-dac") },
  dsd: { atajo: EN_OPCIONES, abrir: () => window.opcionesIrA("salida-dsd") },
  // la tecla EQ (en modo Windows, también la del de Equalizer APO)
  eq: { atajo: EN_EQ, abrir: () => window.peqIrA("peq-activado") },
  ab: { atajo: EN_EQ, abrir: () => window.peqIrA("peq-ab-a") },
  // el mezclador: por la salida elegida o, en modo Windows, por «EQ en todo Windows» (menú de la barra)
  salida: { atajo: "Cambiar en Salida", abrir: () => $("btn-salida").click() },
  modo: {
    atajo: "Cambiar en el menú",
    abrir: () => {
      window.cerrarPops();
      window.barraMini(false);
      senalarAjuste($("modeSys"));
    },
  },
});
const EXPLICA = Object.freeze({
  eq: "Ecualizador paramétrico a 64 bits. No recorta ni pierde resolución.",
  sobre: "Sube la frecuencia solo para el PEQ, para que siga la curva exacta hasta 20 kHz. El DAC recibe su frecuencia de siempre.",
  apo: "Tu EQ, aplicada por Equalizer APO a todo Windows.",
});
const APAGADO = "Apagado";
const eqActivado = () => !!(window.peqActivado && window.peqActivado());
// ¿La EQ cambia algo? (con todas las bandas a 0 dB no hay nada que encender)
const eqConCurva = (eq) => !!eq && (eq.grafica || eq.bandas.some((b) => b.activa && b.ganancia_db !== 0));
// Qué quiere decir cada calidad, en una frase: sale al tocar la calidad (y al pasar por encima).
const Q_DICE = {
  bp: "Llega al DAC idéntico al archivo.",
  enh: "Se aplica DSP a 64 bits (EQ, volumen o formato).",
  los: "El archivo ya viene comprimido con pérdida.",
  sys: "Pasa por el mezclador de Windows.",
  err: "El DAC no responde.",
};

// ¿Es con pérdida lo que suena? Por la pista de la biblioteca o, si no está
// en ella, por lo que dice el decodificador.
function rutaConPerdida(r) {
  const pista = estado && estado.ruta ? pistaPorRuta(estado.ruta) : null;
  if (pista) return calidadArchivo(pista) === "q-lossy";
  if (r && r.calidad === "DIRECTA") return true;
  const dec = r && r.pasos ? r.pasos.find((p) => p.etapa === "DECODIFICADOR") : null;
  return !!(dec && /flotante/i.test(dec.detalle));
}

const corto = (t, n = LETRAS_ROTULO.dac) => String(t || "").trim().split(/[\s(—-]+/)[0].toUpperCase().slice(0, n) || "DAC";
const KHZ = (d) => { const k = String(d || "").match(/([\d.,]+)\s*kHz/i); return k ? k[1].replace(",", ".") : ""; };

// Etapas del camino: q (calidad), z (zona: arc, det, pc, dac), c (rótulo
// corto de la ficha), n (nombre), v (detalle) e i (explicación al tocarlo).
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
    q: los ? "los" : "bp", z: "arc", c: corto(pista ? nombreFormato(pista) : origen && origen.detalle, LETRAS_ROTULO.fuente), n: "Fuente",
    v: origen ? origen.detalle : "", i: (los ? "Archivo con pérdida: le falta información que ya no se recupera. " : "El archivo tal cual, sin pérdida. ") + (dec ? dec.detalle + "." : ""),
  });
  let salida = null;
  for (const p of pasos) {
    const d = p.detalle || "";
    switch (p.etapa) {
      case "ORIGEN": case "DECODIFICADOR": case "DAC": break;
      case "ATENUACIÓN": st.push({ q: "enh", z: "det", c: "ATN", n: "Atenuación", v: d, i: "Baja el volumen lo justo para que el pico no pase de 0 dBFS. Nunca recorta." }); break;
      case "PEQ": st.push({ q: "enh", z: "det", c: "PEQ", n: "PEQ", v: d, i: EXPLICA.eq, aj: "eq" }); break;
      case "COMPARACIÓN A/B": st.push({ q: "enh", z: "det", c: "A/B", n: "Comparación A/B", v: d, i: "A y B suenan a la vez, al mismo volumen. El cambio es instantáneo.", aj: "ab" }); break;
      case "REMUESTREO": { const k = d.split("→")[1]; st.push({ q: "enh", z: "det", c: (KHZ(k) || "RS").replace(".1", "") + "K", n: "Remuestreo", v: d, i: "Frecuencia de salida fija: la pista se convierte con un filtro sinc de 64 bits.", aj: "frecuencia" }); break; }
      case "SOBREMUESTREO": { const f = (e && e.sobremuestreo) || 0; st.push({ q: "enh", z: "det", c: f > SIN_SOBREMUESTREO ? "×" + f : "SOBRE", n: "Sobremuestreo", v: d, i: EXPLICA.sobre, aj: "sobremuestreo" }); break; }
      case "VUELTA": { const k = d.split("→")[1]; st.push({ q: "enh", z: "det", c: (KHZ(k) || "RS").replace(".1", "") + "K", n: "Vuelta a la salida", v: d, i: "Vuelve a la frecuencia del DAC con el mismo filtro sinc de 64 bits.", aj: "sobremuestreo" }); break; }
      case "REMODULACIÓN": st.push({ q: "enh", z: "det", c: "DSD", n: "Vuelta a DSD", v: d, i: "Tras el PEQ, la señal vuelve a DSD con un modulador sigma-delta de 6.º orden y llega al DAC por DoP. El DAC sigue en modo DSD.", aj: "dsd" }); break;
      case "SALIDA": salida = p; break;
      default: st.push({ q: "enh", z: "det", c: corto(p.etapa, LETRAS_ROTULO.etapa), n: p.etapa, v: d, i: d });
    }
  }
  // Etapas apagadas que sonarían al encenderlas: el sobremuestreo, justo antes del PEQ (con el factor que tendría);
  // el PEQ, antes de la salida. En modo Windows la EQ va tras el mezclador (APO).
  const eq = window.peqResumen ? window.peqResumen() : null;
  const iPeq = st.findIndex((x) => x.aj === "eq");
  const posible = (e && e.sobremuestreo_posible) || SIN_SOBREMUESTREO;
  if (iPeq >= 0 && !st.some((x) => x.aj === "sobremuestreo") && posible > SIN_SOBREMUESTREO) {
    st.splice(iPeq, 0, { q: "bp", z: "det", c: "×" + posible, n: "Sobremuestreo", v: APAGADO, i: EXPLICA.sobre, aj: "sobremuestreo", apagada: true });
  }
  if (!sistema && iPeq < 0 && eqConCurva(eq)) st.push({ q: "bp", z: "det", c: "PEQ", n: "PEQ", v: APAGADO, i: EXPLICA.eq, aj: "eq", apagada: true });
  // Salida: exclusiva (el reproductor tiene el dispositivo para él solo) o
  // compartida (pasa por el mezclador de Windows y, en modo sistema, por APO).
  const sd = salida ? salida.detalle : "";
  const compartida = /compartid/i.test(sd) || sistema;
  if (compartida) {
    st.push({ q: "sys", z: "det", c: "MIX", n: "Mezclador de Windows", v: sd || "Salida compartida", i: "Windows lo mezcla con otros programas. Puede remuestrear y cambiar el volumen.", aj: sistema ? "modo" : "salida" });
    if (sistema && eqActivado()) st.push({ q: "enh", z: "det", c: "APO", n: "Equalizer APO", v: "Tu EQ como FIR · para todo Windows", i: EXPLICA.apo, aj: "eq" });
    else if (sistema && eqConCurva(eq)) st.push({ q: "bp", z: "det", c: "APO", n: "Equalizer APO", v: APAGADO, i: EXPLICA.apo, aj: "eq", apagada: true });
  } else if (salida) {
    const dither = /dither/i.test(sd);
    st.push({ q: dither ? "enh" : "bp", z: "pc", c: "PC", n: "Este PC", v: sd, i: /asio/i.test(sd) ? "ASIO: el audio va directo al driver del DAC, sin pasar por Windows." : "Exclusivo: Windows no mezcla ni remuestrea." + (dither ? " Dither TPDF a la resolución del DAC." : ""), ...(dither && { aj: "bits" }) });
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


// La línea de explicación bajo el camino: lo que hace la ficha o la banda tocada (y, si depende de un ajuste, el
// atajo que lo abre, debajo). Tocar otra vez la misma la quita.
let infoAbierta = "";
function infoRuta(id, titulo, texto, q, aj) {
  if (infoAbierta === id) return cerrarInfo();
  mostrarInfo(id, titulo, texto, q, aj, true);
}
// `escribe`: se escribe de nuevo (al tocarla); al rehacerse el camino con la misma ficha, solo cambia el texto.
function mostrarInfo(id, titulo, texto, q, aj, escribe) {
  const inf = $("spInfo");
  infoAbierta = id;
  $("sigPop").querySelectorAll(".ficha, .rb-cal .val, .speq .mk").forEach((x) => x.classList.toggle("on", x.dataset.info === id));
  inf.hidden = false;
  inf.dataset.q = q;
  const atajo = aj ? `<button class="rb-atajo" type="button" data-aj="${aj}">${esc(AJUSTES[aj].atajo)} ›</button>` : "";
  inf.innerHTML = `<b>${esc(titulo)}</b><span>${esc(texto)}</span>${atajo}`;
  if (!escribe) return;
  inf.classList.remove("escribe");
  void inf.offsetWidth;
  inf.classList.add("escribe");
}
function cerrarInfo() {
  infoAbierta = "";
  $("spInfo").hidden = true;
  $("sigPop").querySelectorAll(".on").forEach((x) => x.classList.remove("on"));
}
$("spInfo").addEventListener("click", (ev) => {
  const b = ev.target.closest(".rb-atajo");
  if (b) AJUSTES[b.dataset.aj].abrir();
});
// Cada ficha se nombra por lo que es (no por su sitio), para seguir explicándola si el camino se rehace.
const idFicha = (s) => "etapa-" + s.n;

// Rótulo de una ficha (HTML): la fuente con su formato («FLAC 16/44.1»; en un menú muy estrecho, solo «FLAC»), el DAC
// por su marca y el resto, su rótulo corto.
function rotuloFicha(s) {
  if (s.z !== "arc") return esc(s.c);
  const b = String(s.v).match(/(\d+)\s*bits/), k = KHZ(s.v);
  return esc(s.c) + (b && k ? `<span class="det"> ${b[1]}/${+k}</span>` : "");
}

// El camino: una ficha por etapa, de la fuente al DAC, unidas por flechas que corren mientras suena. Arriba va la vía
// del bit-perfect: la fuente, lo que no toca la señal y el DAC. Lo que la modifica baja a un desvío por debajo y la
// vía ideal sigue por encima en raya discontinua (con su rótulo: «Bit-perfect sin PEQ» si basta con apagarlo). Cada
// ficha lleva el color de lo que hace con la señal; al tocarla se explica.
const VIA = 1, DESVIO = 3;   // filas de la rejilla (entre las dos, el hueco)
// Una etapa apagada no toca la señal: va por donde va ella en ese punto (la vía de la ficha anterior), sin partir un
// desvío en dos.
const carril = (s) => (s.z === "arc" || s.z === "dac" || s.q === "bp" ? VIA : DESVIO);
function dibujarCadena(st, ideal) {
  const cad = $("spCadena");
  const filas = [];
  st.forEach((s, k) => filas.push(s.apagada && k ? filas[k - 1] : carril(s)));
  const hayDesvio = filas.includes(DESVIO);
  const col = (k) => 2 * k + 1;   // columna de la ficha k; entre dos fichas, la de su unión
  const flechas = (fila, k) => `<span class="fl" data-fila="${fila}" data-col="${col(k) + 1}" aria-hidden="true"><span class="tira">${FLECHAS_TIRA}</span></span>`;
  const riel = (k, cls = "") => `<span class="riel${cls}" data-col="${k}" aria-hidden="true"></span>`;
  let html = "";
  st.forEach((s, k) => {
    if (k) {
      const a = filas[k - 1], b = filas[k], c = col(k) - 1;
      if (a === b) html += flechas(a, k - 1) + (a === DESVIO ? riel(c) : "");
      else html += `<span class="codo ${b === DESVIO ? "baja" : "sube"}" data-col="${c}" aria-hidden="true"></span>` + riel(c, b === DESVIO ? " der" : " izq");
    }
    if (filas[k] === DESVIO) html += riel(col(k));
    html += `<button class="ficha q-${s.q}${s.apagada ? " apagada" : ""}" data-fila="${filas[k]}" data-col="${col(k)}" data-k="${k}" data-info="${esc(idFicha(s))}" title="${esc(s.n)}${s.v ? " · " + esc(s.v) : ""}">${rotuloFicha(s)}</button>`;
  });
  // el rótulo de la vía ideal, sobre el primer desvío
  const ini = filas.indexOf(DESVIO);
  if (hayDesvio && ideal) {
    let fin = ini;
    while (filas[fin + 1] === DESVIO) fin++;
    html += `<span class="riel-rotulo" data-desde="${col(ini) - 1}" data-hasta="${col(fin) + 2}" title="Por aquí iría la señal sin tocarla">${esc(ideal)}</span>`;
  }
  cad.innerHTML = html;
  cad.classList.toggle("con-desvio", hayDesvio);
  cad.style.gridTemplateColumns = st.map(() => "auto").join(" var(--union) ");
  // cada pieza en su sitio de la rejilla, y apareciendo un poco después que la anterior
  cad.querySelectorAll("[data-col]").forEach((el) => {
    el.style.gridColumn = el.dataset.col;
    el.style.gridRow = el.classList.contains("codo") ? `${VIA} / ${DESVIO + 1}` : el.dataset.fila || VIA;
    el.style.setProperty("--i", el.dataset.col - 1);
  });
  cad.querySelectorAll(".riel-rotulo").forEach((el) => { el.style.gridColumn = `${el.dataset.desde} / ${el.dataset.hasta}`; el.style.gridRow = VIA; });
  cad.onclick = (ev) => {
    const b = ev.target.closest(".ficha");
    if (!b) return;
    const s = st[+b.dataset.k];
    infoRuta(b.dataset.info, tituloFicha(s), s.i, s.q, s.aj);
  };
  // la ficha que se explicaba sigue explicada (p. ej. tras cambiar su ajuste); si ya no está, se cierra
  const sigue = st.find((s) => idFicha(s) === infoAbierta);
  if (sigue) mostrarInfo(infoAbierta, tituloFicha(sigue), sigue.i, sigue.q, sigue.aj, false);
  else if (infoAbierta.startsWith("etapa-")) cerrarInfo();
}
const tituloFicha = (s) => s.n + (s.v ? " · " + s.v : "");

// La EQ que suena: perfil, bandas y preamp como filas de la BIOS y, debajo, la forma de la curva que calcula el
// motor (una marca por banda, hueca si está apagada; al tocarla, sus datos en la línea de explicación).
function dibujarCurvaEq(sistema, eq) {
  const svg = $("spEq");
  const fmt = (n) => String(n).replace(".", ",").replace("-", "−");
  const on = eq.bandas.filter((b) => b.activa).length;
  const fila = (k, v) => `<div class="rb-fila"><span class="k">${k}</span><span class="guia"></span><span class="v">${esc(v)}</span></div>`;
  $("spEqDatos").innerHTML = fila("Perfil", eq.nombre || "Tu EQ")
    + fila("Bandas", sistema ? "En Equalizer APO" : `${on} de ${eq.bandas.length}`)
    + fila("Preamp", `${fmt(eq.preamp_db.toFixed(1))} dB${eq.auto ? " auto" : ""}`)
    + (eq.grafica ? fila("Curva gráfica", "Sí") : "");
  $("spEqDatos").querySelectorAll(".rb-fila").forEach((el, i) => el.style.setProperty("--i", i));
  const C = CURVA_EQ;
  svg.innerHTML = `<defs><pattern id="spT-eq" width="${C.TRAMA_PASO}" height="${C.TRAMA_PASO}" patternUnits="userSpaceOnUse" patternTransform="rotate(${C.TRAMA_GRADOS})"><rect width="${C.TRAMA_RAYA}" height="${C.TRAMA_PASO}" class="pt-eq"/></pattern></defs>`;
  const { X0, X1, Y0, Y1, RANGO_DB: R } = C;
  const decadas = Math.log10(C.F_MAX_HZ / C.F_MIN_HZ);
  const fx = (f) => X0 + (Math.log10(f) - Math.log10(C.F_MIN_HZ)) / decadas * (X1 - X0);
  const gy = (g) => (Y0 + Y1) / 2 - Math.max(-R, Math.min(R, g)) / R * (Y1 - Y0) / 2;
  const en = (f) => curvasEq.valorEn(eq.frecuencias, eq.total_db, f);
  C.ROTULOS.forEach(([f]) => svgAdd(svg, "path", { class: "grid", d: `M${fx(f)} ${Y0}V${Y1}` }));
  svgAdd(svg, "path", { class: "cero", d: `M${X0} ${gy(0)}H${X1}` });
  C.ROTULOS.forEach(([f, l]) => svgAdd(svg, "text", { x: fx(f), y: C.ROTULOS_Y, "text-anchor": "middle" }, l));
  const pts = [];
  for (let i = 0; i <= C.PUNTOS; i++) { const f = C.F_MIN_HZ * Math.pow(C.F_MAX_HZ / C.F_MIN_HZ, i / C.PUNTOS); pts.push([fx(f), gy(en(f))]); }
  const linea = pts.map((p, i) => (i ? "L" : "M") + p[0].toFixed(1) + " " + p[1].toFixed(1)).join("");
  svgAdd(svg, "path", { class: "area", d: linea + `L${X1} ${gy(0)}L${X0} ${gy(0)}Z` });
  svgAdd(svg, "path", { class: "curva", d: linea, pathLength: 1 });
  const { NOMBRE_TIPO } = curvasEq;
  eq.bandas.forEach((b, k) => {
    const f = Math.min(C.F_MAX_HZ, Math.max(C.F_MIN_HZ, b.frecuencia));
    const g = svgAdd(svg, "g", { class: "mk" + (b.activa ? "" : " off"), "data-b": k, "data-info": `banda-${k}`, tabindex: 0, role: "button", "aria-label": `Banda ${k + 1}: ${NOMBRE_TIPO[b.tipo] || b.tipo} ${Math.round(b.frecuencia)} Hz` });
    svgAdd(g, "rect", { x: fx(f) - C.MARCA_LADO / 2, y: gy(b.activa ? en(f) : 0) - C.MARCA_LADO / 2, width: C.MARCA_LADO, height: C.MARCA_LADO });
    g.style.setProperty("--i", k);
  });
  const info = (k) => {
    const b = eq.bandas[k];
    const f = b.frecuencia >= HZ_POR_KHZ ? fmt(+(b.frecuencia / HZ_POR_KHZ).toFixed(2)) + " kHz" : Math.round(b.frecuencia) + " Hz";
    infoRuta(`banda-${k}`, `Banda ${k + 1} · ${NOMBRE_TIPO[b.tipo] || b.tipo}${b.activa ? "" : " · apagada"}`, `${f} · ${b.ganancia_db > 0 ? "+" : ""}${fmt(b.ganancia_db)} dB · Q ${fmt(b.q)}`, "enh");
  };
  svg.onclick = (ev) => { const m = ev.target.closest(".mk"); if (m) info(+m.dataset.b); };
  svg.onkeydown = (ev) => { const m = ev.target.closest(".mk"); if (m && (ev.key === "Enter" || ev.key === " ")) { ev.preventDefault(); info(+m.dataset.b); } };
}

// Comprobaciones, plegadas: en la cabecera cuántas están bien y el testigo de la peor, como en el arranque de un
// sistema («[ OK ]»); dentro, cada una con su testigo y sus lecturas como filas de la BIOS (qué se mide ···· cuánto
// da; lo que significa, al pasar por encima). Como el tiempo comprobado cambia cada segundo, si son las mismas
// lecturas solo se cambian los valores: así no se repite la animación.
const TESTIGO = Object.freeze({ bien: "OK", aviso: "Aviso", mal: "Fallo" });
const RANGO_TESTIGO = Object.freeze({ bien: 0, aviso: 1, mal: 2 });
const testigo = (r) => `<i class="testigo ${esc(r)}">${esc(TESTIGO[r] || "—")}</i>`;
let formaChk = "";
function pintarComprobaciones(lista) {
  const forma = JSON.stringify(lista.map((c) => [c.titulo, (c.lecturas || []).map((l) => l.nombre)]));
  const ul = $("comprobaciones");
  if (forma === formaChk) {
    ul.querySelectorAll(":scope > li").forEach((li, i) => {
      const c = lista[i];
      if (li.className !== c.resultado) {
        li.className = c.resultado;
        li.querySelector(".testigo").outerHTML = testigo(c.resultado);
      }
      li.querySelectorAll(".v").forEach((dd, j) => {
        const l = c.lecturas && c.lecturas[j];
        const v = l ? l.valor : c.detalle;
        if (dd.textContent !== v) dd.textContent = v;
        dd.className = "v " + (l ? l.resultado : "");
      });
    });
  } else {
    formaChk = forma;
    ul.innerHTML = lista.map((c) => {
      const lect = (c.lecturas || []).map((l) => `<div class="rb-fila" title="${esc(l.nota)}"><dt class="k">${esc(l.nombre)}</dt><span class="guia"></span><dd class="v ${esc(l.resultado)}">${esc(l.valor)}</dd></div>`).join("");
      return `<li class="${esc(c.resultado)}"><div class="ch">${testigo(c.resultado)}<span>${esc(c.titulo)}</span></div>`
        + (lect ? `<dl>${lect}</dl>` : `<p class="v">${esc(c.detalle)}</p>`) + "</li>";
    }).join("");
    ul.querySelectorAll(".rb-fila").forEach((el, i) => el.style.setProperty("--i", i));
  }
  const bien = lista.filter((c) => c.resultado === "bien").length;
  const peor = lista.reduce((w, c) => ((RANGO_TESTIGO[c.resultado] ?? 0) > (RANGO_TESTIGO[w] ?? 0) ? c.resultado : w), "bien");
  const resumen = lista.length ? `<span class="cuenta">${bien} de ${lista.length}</span>${testigo(peor)}` : "";
  if ($("spChkResumen").innerHTML !== resumen) $("spChkResumen").innerHTML = resumen;
}

// Notas, plegadas: lo que va antes de los dos puntos como título y el resto debajo, atenuado.
function pintarNotas(notas) {
  $("spNotasSec").hidden = !notas.length;
  $("spNotasCuenta").textContent = notas.length || "";
  $("notas").innerHTML = notas.map((n) => {
    const i = n.indexOf(":");
    return i > 0 ? `<li><b>${esc(n.slice(0, i))}</b><span>${esc(n.slice(i + 1).trim())}</span></li>` : `<li><b>${esc(n)}</b></li>`;
  }).join("");
}

// Pinta la ruta de señal. Cada parte se rehace solo si cambia lo suyo, para no repetir sus animaciones ni perder la
// ficha elegida.
let claveCadena = "", claveEq = "";
function pintarRuta(r) {
  const e = estado;
  const pop = $("sigPop");
  const val = $("spName");
  if (!r && !(e && e.dac === "perdido")) {
    if (claveCadena === "vacia") return;
    claveCadena = "vacia"; claveEq = formaChk = "";
    pop.dataset.q = "none";
    val.textContent = "Parado";
    val.removeAttribute("title");
    val.onclick = null;
    $("spCadena").innerHTML = '<span class="rb-vacio">Nada suena</span>';
    $("spEqSec").hidden = true;
    $("comprobaciones").innerHTML = $("spChkResumen").innerHTML = "";
    pintarNotas([]);
    delete $("notas").dataset.clave;
    cerrarInfo();
    return;
  }
  const st = etapasRuta(e, r);
  const peor = calidadRuta(st);
  const sistema = document.body.classList.contains("modo-sistema");
  const eq = window.peqResumen ? window.peqResumen() : null;
  // La vía ideal: bit-perfect sin el PEQ solo si basta con apagarlo (no con la frecuencia de salida fija ni en modo
  // sistema); si no, solo se marca como la ideal.
  const hay = (q) => st.some((x) => x.q === q);
  const fija = st.some((x) => x.n === "Remuestreo") || /fija/i.test(JSON.stringify((r && r.notas) || []));
  const basta = !sistema && !fija && !hay("sys") && !!(eq && eq.activado);
  const ideal = hay("los") ? (basta ? "Sin PEQ" : "Sin procesar") : basta ? "Bit-perfect sin PEQ" : "Bit-perfect";
  const cCadena = JSON.stringify(st) + sistema + ideal;
  if (cCadena !== claveCadena) {
    claveCadena = cCadena;
    pop.dataset.q = peor;
    val.textContent = Q_NOMBRE[peor];
    val.title = Q_DICE[peor] || "";
    val.dataset.info = "calidad";
    val.onclick = () => infoRuta("calidad", Q_NOMBRE[peor], Q_DICE[peor] || "", peor);
    // la calidad o una banda se dejan de explicar al cambiar el camino (como antes); una ficha, solo si ya no está
    if (infoAbierta && !infoAbierta.startsWith("etapa-")) cerrarInfo();
    dibujarCadena(st, ideal);
  }
  const conEq = !!(eq && eq.activado && eq.frecuencias && eq.frecuencias.length);
  const cEq = conEq ? JSON.stringify([eq.nombre, eq.preamp_db, eq.auto, eq.grafica, eq.bandas, eq.total_db, sistema]) : "";
  if (cEq !== claveEq) {
    claveEq = cEq;
    $("spEqSec").hidden = !conEq;
    if (conEq) dibujarCurvaEq(sistema, eq);
  }
  pintarComprobaciones((r && r.comprobaciones) || []);
  const notas = (r && r.notas) || [];
  if ($("notas").dataset.clave !== JSON.stringify(notas)) { $("notas").dataset.clave = JSON.stringify(notas); pintarNotas(notas); }
}
