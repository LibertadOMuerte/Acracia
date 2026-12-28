// Calidad real (como el AudioScan de Audirvana): ¿es un FLAC de verdad o viene de un MP3, de un CD subido a
// hi-res o de 16 bits rellenados? El análisis lo hace el motor (audio/autenticidad.rs) en segundo plano y guarda
// cada informe en la biblioteca: lo que ya se analizó sale al momento.
//
// Dos maneras de abrirlo:
// - Biblioteca ▾ › Calidad real…: toda la biblioteca sin pérdida (solo lo nuevo o cambiado), con las sospechosas.
// - Clic derecho en pistas o en un álbum: esas pistas.
// Arriba, la pista elegida: portada, veredicto y espectro, con lo que falta marcado. Debajo, la tabla con todas: lo que
// dice el archivo, la calidad real y el veredicto de cada una, con lo que falla primero si es toda la biblioteca.
"use strict";

(() => {
  const SONDEO_MS = 500;
  const SONDEOS_POR_RECARGA = 4;      // con muchas pistas, la lista se rehace cada 2 s mientras se analiza
  // Gráfica
  const GRAFICA_DB_MIN = -150, GRAFICA_DB_MAX = 0;
  const GRAFICA_MARGEN = Object.freeze({ izq: 2, der: 2, arriba: 26, abajo: 24 }); // px CSS: rótulos de arriba y de abajo
  const PASOS_KHZ = [5, 10, 20, 40];  // el primero que deja como mucho MAX_MARCAS_KHZ marcas
  const MAX_MARCAS_KHZ = 10;
  // Hasta dónde llega cada formato: los MP3, donde suele cortar cada tasa (como TASAS_POR_CORTE en autenticidad.rs)
  // (solo en los archivos de hasta 48 kHz: en los demás no caben)
  const REFERENCIAS = Object.freeze([
    { hz: 16_800, rotulo: "MP3 128", mp3: true }, { hz: 18_900, rotulo: "192", mp3: true }, { hz: 20_500, rotulo: "320", mp3: true },
    { hz: 22_050, rotulo: "CD" }, { hz: 48_000, rotulo: "96 kHz" }, { hz: 96_000, rotulo: "192 kHz" },
  ]);
  const MP3_HASTA_NYQUIST_HZ = 24_000;
  const HUECO_ROTULOS = 8;            // px CSS mínimos entre dos rótulos; el que no cabe no se escribe
  const TRAMA_PX = 3;                 // celda de la trama que rellena el espectro
  const RAYADO_PX = 6;                // separación del rayado de lo que falta
  const ALTO_CARTEL = 24, MARGEN_CARTEL = 9; // px CSS del cartel «Corta a…»
  const TRAZADO_MS = 200;             // la curva se traza de izquierda a derecha al elegir una pista
  const FUENTE_GRAFICA = "13px 'Roboto Mono', monospace";
  const CELDAS_AVANCE = 16;           // barra «▓▓░░» del análisis
  const VEREDICTOS = Object.freeze({
    falso: { nombre: "Falso", una: "falsa", varias: "falsas", orden: 0 },
    dudoso: { nombre: "En duda", una: "en duda", varias: "en duda", orden: 1 },
    autentico: { nombre: "Auténtico", una: "auténtica", varias: "auténticas", orden: 2 },
  });
  const CODECS = Object.freeze({ mp3: "MP3", aac: "AAC", vorbis: "Ogg Vorbis" });

  const dlg = $("dialogo-calidad");
  if (!dlg) return;
  const lista = $("cr-lista");

  let ids = null;          // pistas pedidas (null = toda la biblioteca)
  let filas = new Map();   // id → { informe, error }
  let vistas = [];         // pistas de la lista, en orden
  let elegida = null;      // id de la que se ve
  let sondeo = 0, sondeos = 0;
  let turno = 0;           // descarta respuestas de una apertura anterior
  const espectros = new Map();
  let trazado = 0;         // fotograma pendiente de la curva
  const sinMovimiento = window.matchMedia("(prefers-reduced-motion: reduce)");

  const khz = (hz) => (hz / HZ_POR_KHZ).toLocaleString("es", { maximumFractionDigits: 1 });
  // Pista de un id: un índice que se rehace cuando la biblioteca se recarga.
  let porId = new Map(), porIdDe = null;
  function pistaDe(id) {
    if (porIdDe !== pistas) { porIdDe = pistas; porId = new Map(pistas.map((p) => [p.id, p])); }
    return porId.get(id);
  }

  // Línea del pie: solo dice algo mientras se analiza o si algo falla. `parte`: de 0 a 1, dibuja la barra.
  function mensaje(texto, tipo = "", parte = null) {
    const m = $("cr-msj");
    m.className = "vm-estado" + (tipo ? " " + tipo : "");
    m.querySelector(".vm-txt").textContent = texto;
    const llenas = parte == null ? 0 : Math.round(parte * CELDAS_AVANCE);
    m.querySelector(".vm-avance").textContent = parte == null ? "" : "▓".repeat(llenas) + "░".repeat(CELDAS_AVANCE - llenas);
  }

  // ---------------------------------------------------------------- textos del informe
  const conPerdida = (i) => i.declarada === "con_perdida";
  const cifras = (bits, hz) => (bits ? `${bits}/${khz(hz)}` : `${khz(hz)} kHz`);
  const dice = (i) => `${i.codec} ${cifras(conPerdida(i) ? null : i.bits, i.frecuencia)}`;
  // Lo que es de verdad: el códec del que viene («MP3 128») o los bits y la frecuencia reales.
  function es(i) {
    if (conPerdida(i)) return dice(i);
    if (i.perdida) return [CODECS[i.huella ? i.huella.codec : "mp3"], i.kbps].filter(Boolean).join(" ");
    return cifras(i.bits_reales || i.bits, i.desde_hz || i.frecuencia);
  }
  // El veredicto de una pista, como se escribe: [texto, clase].
  function veredicto(f) {
    if (!f) return ["Sin analizar", "neutro"];
    if (!f.informe) return ["Error", "falso"];
    if (conPerdida(f.informe)) return ["Con pérdida", "neutro"];
    const v = f.informe.veredicto;
    return [VEREDICTOS[v].nombre, v === "autentico" ? "neutro" : v];
  }

  // ---------------------------------------------------------------- la lista
  function veredictoDe(id) {
    const f = filas.get(id);
    return f && f.informe ? f.informe.veredicto : null;
  }
  function calcularVistas() {
    const base = ids ? ids.map(pistaDe).filter(Boolean) : [...filas.keys()].map(pistaDe).filter(Boolean);
    if (!ids) {
      const orden = (p) => (VEREDICTOS[veredictoDe(p.id)] || { orden: Infinity }).orden;
      base.sort((a, b) => orden(a) - orden(b) || a.artista_album.localeCompare(b.artista_album, "es") || a.album.localeCompare(b.album, "es") || (a.disco || 0) - (b.disco || 0) || (a.numero || 0) - (b.numero || 0));
    }
    vistas = base;
  }
  // Cuántas hay de cada veredicto: una línea de texto, como la salida de una utilidad de terminal (sin glifo, para que no parezca una fila pulsable).
  function pintarCuenta() {
    const informes = [...filas.values()].map((f) => f.informe).filter((i) => i && !conPerdida(i));
    const trozos = Object.entries(VEREDICTOS).map(([clave, v]) => [clave, v, informes.filter((i) => i.veredicto === clave).length]).filter(([, , n]) => n);
    $("cr-cuenta").innerHTML = trozos.map(([, v, n]) => `<li><b class="n">${n}</b> ${n === 1 ? v.una : v.varias}</li>`).join("");
  }
  function filaLista(p) {
    const f = filas.get(p.id);
    const i = f && f.informe;
    const [nombre, clase] = veredicto(f);
    return `<li><button type="button" class="cr-fila cr-p" data-id="${p.id}" aria-current="${p.id === elegida}">` +
      `<span>${esc(p.titulo)}</span><span class="cr-artista">${esc(p.artista || "")}</span>` +
      `<span class="cr-archivo">${i ? esc(dice(i)) : ""}</span><span${clase === "neutro" ? ' class="neutro"' : ""}>${i ? esc(es(i)) : ""}</span>` +
      `<span class="${clase}">${nombre}</span></button></li>`;
  }
  function pintarLista() {
    calcularVistas();
    const conFoco = lista.contains(document.activeElement);
    lista.innerHTML = vistas.map(filaLista).join("");
    pintarCuenta();
    if (!vistas.some((p) => p.id === elegida)) {
      const primera = vistas.find((p) => ["falso", "dudoso"].includes(veredictoDe(p.id))) || vistas[0];
      ver(primera ? primera.id : null);
    }
    const actual = conFoco && lista.querySelector('[aria-current="true"]');
    if (actual) actual.focus();
  }

  // ---------------------------------------------------------------- la ficha de la pista
  let pintada = null;      // informe ya dibujado: el sondeo no repinta lo que no cambia
  function pintarCabecera(p) {
    $("cr-titulo").textContent = p ? p.titulo : "";
    $("cr-de").textContent = p ? p.artista || "" : "";
    const img = $("cr-portada");
    if (img.dataset.id === String(p ? p.id : "")) return;
    img.dataset.id = p ? p.id : "";
    if (!p) { img.hidden = true; return; }
    invoke("portada", { id: p.id }).catch(() => null).then((u) => {
      if (img.dataset.id === String(p.id)) ponerPortada(img, u);
    });
  }
  // Una portada nueva sale encendiéndose (dialogos.css, .cr-marco img); entre pistas del mismo álbum se queda quieta.
  function ponerPortada(img, url) {
    if (url && !img.hidden && img.getAttribute("src") === url) return;
    img.hidden = true;
    if (!url) return;
    img.src = url;
    void img.offsetWidth; // que la animación empiece de nuevo
    img.hidden = false;
  }
  function pintarInforme(i) {
    const [nombre, clase] = veredicto({ informe: i });
    $("cr-veredicto").textContent = nombre;
    $("cr-veredicto").className = `cr-veredicto ${clase}`;
    $("cr-grafica").setAttribute("aria-label", `Espectro medio. ${i.corte_hz ? `El sonido llega hasta ${khz(i.corte_hz)} kHz de ${khz(i.frecuencia / 2)}.` : `El sonido llega hasta el final, ${khz(i.frecuencia / 2)} kHz.`}`);
  }
  async function ver(id) {
    elegida = id;
    lista.querySelectorAll(".cr-p").forEach((b) => b.setAttribute("aria-current", String(Number(b.dataset.id) === id)));
    const p = id != null ? pistaDe(id) : null;
    const f = id != null ? filas.get(id) : null;
    const i = f && f.informe;
    pintarCabecera(p);
    $("cr-grafica").hidden = !i;
    $("cr-espera").hidden = !p || !!i;
    $("cr-espera").className = "vm-vacio" + (f && f.error ? " mal" : "");
    $("cr-espera").textContent = f && f.error ? f.error : "Analizando…";
    if (!i) { pintada = null; $("cr-veredicto").textContent = ""; return; }
    const firma = id + JSON.stringify(i);
    if (firma === pintada) return;
    pintada = firma;
    pintarInforme(i);
    const mio = turno;
    let e = espectros.get(id);
    if (!e) {
      dibujar(null, null);
      try { e = await invoke("calidad_espectro", { id }); } catch (_) { e = null; }
      if (mio !== turno) return;
      if (e) espectros.set(id, e);
    }
    if (elegida === id) trazar(e, i);
  }
  // La curva entra de izquierda a derecha, en un instante.
  function trazar(e, i) {
    cancelAnimationFrame(trazado);
    if (sinMovimiento.matches) return dibujar(e, i);
    const inicio = performance.now();
    const paso = (t) => {
      const parte = Math.min(1, Math.max(0, t - inicio) / TRAZADO_MS);
      dibujar(e, i, parte);
      if (parte < 1) trazado = requestAnimationFrame(paso);
    };
    trazado = requestAnimationFrame(paso);
  }

  // Relleno en trama, como el resto del programa (sin degradados)
  function trama(c, color) {
    const t = document.createElement("canvas");
    t.width = t.height = TRAMA_PX;
    const g = t.getContext("2d");
    g.fillStyle = color;
    g.fillRect(0, 0, 1, 1);
    return c.createPattern(t, "repeat");
  }
  // Espectro medio: eje lineal en kHz hasta Nyquist. Arriba, hasta dónde llega cada formato; si el audio se queda
  // corto y eso lo delata, lo que falta va rayado y con su cartel. `parte`: hasta dónde se ha trazado (0 a 1).
  function dibujar(e, i, parte = 1) {
    const lienzo = $("cr-grafica");
    const caja = lienzo.getBoundingClientRect();
    const r = window.devicePixelRatio || 1;
    lienzo.width = Math.max(1, Math.round(caja.width * r));
    lienzo.height = Math.max(1, Math.round(caja.height * r));
    const c = lienzo.getContext("2d");
    c.setTransform(r, 0, 0, r, 0, 0);
    if (!e || !e.db.length) return;
    const css = getComputedStyle(dlg);
    const color = (v) => css.getPropertyValue(v).trim();
    const M = GRAFICA_MARGEN;
    const ancho = caja.width - M.izq - M.der, alto = caja.height - M.arriba - M.abajo;
    const abajo = M.arriba + alto, derecha = M.izq + ancho;
    const x = (hz) => M.izq + (hz / e.nyquist_hz) * ancho;
    const y = (db) => M.arriba + (GRAFICA_DB_MAX - Math.max(GRAFICA_DB_MIN, Math.min(GRAFICA_DB_MAX, db))) / (GRAFICA_DB_MAX - GRAFICA_DB_MIN) * alto;
    const linea = (x0, y0, x1, y1) => { c.beginPath(); c.moveTo(x0, y0); c.lineTo(x1, y1); c.stroke(); };
    const nitido = (v) => Math.round(v) + 0.5;
    c.font = FUENTE_GRAFICA;
    c.lineWidth = 1;
    // ejes
    c.strokeStyle = color("--rule");
    c.fillStyle = color("--dim");
    linea(M.izq, nitido(abajo), derecha, nitido(abajo));
    c.textBaseline = "alphabetic";
    c.textAlign = "center";
    const paso = PASOS_KHZ.find((k) => e.nyquist_hz / HZ_POR_KHZ / k <= MAX_MARCAS_KHZ) || PASOS_KHZ[PASOS_KHZ.length - 1];
    for (let k = paso; k * HZ_POR_KHZ < e.nyquist_hz; k += paso) c.fillText(k === paso ? `${k} kHz` : String(k), x(k * HZ_POR_KHZ), caja.height - 5);
    // hasta dónde llega cada formato: de derecha a izquierda, que lo de más calidad no se quede sin sitio
    c.setLineDash([2, 3]);
    let libre = derecha + HUECO_ROTULOS;
    for (const ref of [...REFERENCIAS].reverse()) {
      if (ref.hz > e.nyquist_hz || (ref.mp3 && e.nyquist_hz > MP3_HASTA_NYQUIST_HZ)) continue;
      const medio = c.measureText(ref.rotulo).width / 2;
      const centro = Math.min(x(ref.hz), derecha - medio);
      if (centro + medio > libre - HUECO_ROTULOS) continue;
      libre = centro - medio;
      c.fillText(ref.rotulo, centro, M.arriba - 9);
      linea(nitido(x(ref.hz)), M.arriba - 5, nitido(x(ref.hz)), abajo);
    }
    c.setLineDash([]);
    // el espectro
    const paso_hz = e.nyquist_hz / e.db.length;
    c.save();
    c.beginPath(); c.rect(M.izq, M.arriba, ancho * parte, alto); c.clip();
    c.beginPath();
    c.moveTo(M.izq, abajo);
    e.db.forEach((db, k) => c.lineTo(x((k + 0.5) * paso_hz), y(db)));
    c.lineTo(derecha, abajo);
    c.fillStyle = trama(c, color("--trama-espectro"));
    c.fill();
    c.strokeStyle = color("--ink");
    c.beginPath();
    e.db.forEach((db, k) => { const px = x((k + 0.5) * paso_hz), py = y(db); if (k) c.lineTo(px, py); else c.moveTo(px, py); });
    c.stroke();
    c.restore();
    // lo que falta
    if (parte < 1 || !i || !i.corte_hz || i.veredicto === "autentico" || !(i.desde_hz || i.kbps)) return;
    const falso = i.veredicto === "falso", tinta = color(falso ? "--sangre" : "--claw"), x0 = x(i.corte_hz);
    c.save();
    c.beginPath(); c.rect(x0, M.arriba, derecha - x0, alto); c.clip();
    c.strokeStyle = tinta;
    c.globalAlpha = 0.35;
    for (let d = x0 - alto; d < derecha; d += RAYADO_PX) linea(d, abajo, d + alto, M.arriba);
    c.restore();
    c.strokeStyle = tinta;
    linea(nitido(x0), M.arriba, nitido(x0), abajo);
    const cartel = `Corta a ${khz(i.corte_hz)} kHz`;
    const anchoCartel = c.measureText(cartel).width + 2 * MARGEN_CARTEL;
    const xc = Math.min(x0, derecha - anchoCartel), yc = M.arriba + 8;
    c.fillStyle = tinta;
    c.fillRect(xc, yc, anchoCartel, ALTO_CARTEL);
    c.fillStyle = falso ? color("--ink") : "#000";
    c.textAlign = "left";
    c.textBaseline = "middle";
    c.fillText(cartel, xc + MARGEN_CARTEL, yc + ALTO_CARTEL / 2 + 1);
  }

  // ---------------------------------------------------------------- análisis y sondeo
  async function recargar() {
    const mio = turno;
    let r = [];
    try { r = await invoke("calidad_informes", { ids: ids || [] }); } catch (_) { return; }
    if (mio !== turno) return;
    filas = new Map(r.map((f) => [f.id, { informe: f.informe, error: f.error }]));
    pintarLista();
    if (elegida != null) ver(elegida);
  }
  function pintarEstado(est) {
    $("cr-parar").hidden = !est.activo;
    if (est.activo) return mensaje(ids && ids.length === 1 ? "Analizando…" : `Analizando ${est.hechas} de ${est.total}`, "", est.total > 1 ? est.hechas / est.total : null);
    mensaje(filas.size || ids ? "" : "No hay archivos sin pérdida que analizar.");
  }
  async function sondear() {
    clearTimeout(sondeo);
    const mio = turno;
    let est;
    try { est = await invoke("calidad_estado"); } catch (_) { return; }
    if (mio !== turno || !dlg.open) return;
    sondeos++;
    if (!est.activo || sondeos % SONDEOS_POR_RECARGA === 0 || ids) await recargar();
    if (mio !== turno) return;
    pintarEstado(est);
    if (est.activo) sondeo = setTimeout(sondear, SONDEO_MS);
  }
  async function analizar() {
    const mio = turno;
    try { await invoke("calidad_analizar", { ids: ids || [], rehacer: false }); } catch (e) { return mensaje(String(e), "mal"); }
    if (mio === turno) sondear();
  }

  // ---------------------------------------------------------------- abrir y teclado
  // ids: las pistas a analizar; sin ids, toda la biblioteca.
  window.abrirCalidad = async (pedidas) => {
    turno++;
    ids = pedidas && pedidas.length ? [...pedidas] : null;
    filas = new Map();
    elegida = null;
    pintada = null;
    sondeos = 0;
    espectros.clear();
    dlg.dataset.modo = ids ? "elegidas" : "biblioteca";
    pintarCabecera(null);
    if (!dlg.open) dlg.showModal();
    mensaje("");
    await recargar();
    const actual = lista.querySelector('.cr-p[aria-current="true"]');
    if (actual) actual.focus();
    else $("cr-cerrar").focus();
    analizar();
  };

  lista.addEventListener("click", (e) => {
    const b = e.target.closest(".cr-p");
    if (b) ver(Number(b.dataset.id));
  });
  $("cr-parar").addEventListener("click", () => invoke("calidad_parar").catch(() => {}));
  $("cr-cerrar").addEventListener("click", () => dlg.close());
  dlg.addEventListener("close", () => { turno++; clearTimeout(sondeo); cancelAnimationFrame(trazado); });
  dlg.addEventListener("keydown", (e) => {
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && e.target.closest && e.target.closest("#cr-lista")) {
      e.preventDefault();
      const botones = [...lista.querySelectorAll(".cr-p")];
      const b = botones[botones.indexOf(e.target.closest(".cr-p")) + (e.key === "ArrowDown" ? 1 : -1)];
      if (b) { b.focus(); ver(Number(b.dataset.id)); }
    }
  });
  new ResizeObserver(() => { if (dlg.open && elegida != null) dibujar(espectros.get(elegida), (filas.get(elegida) || {}).informe); }).observe($("cr-grafica"));
})();
