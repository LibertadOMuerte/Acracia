// Interfaz del reproductor. Sin framework: llama a los comandos Tauri con
// invoke y adapta la frecuencia de consulta a la reproducción y la visibilidad.
"use strict";

// Unidades (globales: las usan también los demás scripts de la interfaz).
const MS_POR_SEGUNDO = 1000;
const SEGUNDOS_POR_MINUTO = 60;
const MS_POR_DIA = 24 * 60 * 60 * MS_POR_SEGUNDO;
const HZ_POR_KHZ = 1000;
const POR_CIENTO = 100;
const DECIMAS = 10, CENTESIMAS = 100, MILESIMAS = 1000; // para redondear o sacar fracciones decimales
const CIFRAS_ANIO = 4; // las fechas llegan como «AAAA-MM-DD»
const CANALES_RGB = 3, CANALES_RGBA = 4, CANAL_MAX = 255; // píxeles de un lienzo: RGBA de 8 bits

const DURACION_AVISO_MS = 3500;
const RANGO_ATENUADOR_DB = 80;
// `cambio`: tras una orden, mientras el motor pasa de una pista a otra, se vuelve a mirar enseguida (como mucho
// CAMBIO_PISTA_MAX_MS: si tarda más, se enseña lo que diga).
const SONDEO_MS = Object.freeze({ reproduciendo: 250, reposo: 500, oculta: 1000, cambio: 40 });
const CAMBIO_PISTA_MAX_MS = 3000;
const ESPERA_PISTA_MS = 8000;             // una pista pulsada se marca en el acto; si en este tiempo no suena, se desmarca
const VOLUMEN_MS = Object.freeze({ visible: 1000, oculta: 5000, repintado: 300, aviso: 1500 });
// Volumen
const UMBRAL_SUBIDA_DB = 6;               // una subida de volumen de golpe desde aquí pide confirmación (DAC y EQ)
const UMBRAL_SIGNO_DB = 0.05;             // por debajo, con una cifra decimal se lee 0,0 dB: sin signo
const PASO_MINIMO_VOLUMEN_DB = 0.25;
const PASO_RUEDA_ATENUADOR_DB = 1;
// Nota bajo los volúmenes del menú de Salida, solo en compartido. En exclusivo no hay nota: la barra apagada ya dice
// «Control de volumen desactivado».
const AVISO_VOLUMEN_COMPARTIDO = "Compartido: el volumen baja la señal antes del mezclador de Windows.";
// Tabla de pistas (virtual: solo se escriben las filas que se ven y un margen)
const PISTAS_PREANALISIS = 2;
const MARGEN_FILAS = 28;
const ALTURA_EM = { pista: 2, album: 3.25, disco: 2.25 };
const ALTURA_EM_CANCIONES = { ...ALTURA_EM, pista: 1.75 };  // canciones de una búsqueda: renglones del tracklist, con portadita
// Donde se deja el menú nativo del clic derecho (cortar, copiar, pegar); en el resto de la ventana se bloquea.
const CAMPOS_CON_MENU_NATIVO = "input, textarea, [contenteditable]:not([contenteditable='false'])";

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

// La ventana nunca se desplaza entera: solo la biblioteca, el PEQ y el
// lateral tienen barra propia. Si el foco o un scrollIntoView intentan mover
// la página (body tiene overflow: hidden, pero eso no lo impide), se deshace
// para que la barra superior y el transporte no se salgan de su sitio.
window.addEventListener("scroll", () => {
  if (window.scrollX || window.scrollY) window.scrollTo(0, 0);
});
// El menú propio del WebView («Guardar imagen como», «Copiar imagen», «Inspeccionar»…) no pinta nada aquí: ni en
// las portadas ni en ninguna otra imagen o lienzo. Los menús propios (pistas, álbum) llaman a preventDefault en su
// elemento y siguen igual; los campos de texto conservan el nativo.
document.addEventListener("contextmenu", (e) => {
  if (!e.target.closest?.(CAMPOS_CON_MENU_NATIVO)) e.preventDefault();
});
const $ = (id) => document.getElementById(id);

let pistas = [];       // biblioteca completa
let listaActual = null; // lista de reproducción abierta ({id, nombre, pistas}) o null (biblioteca.js)
let visibles = [];     // pistas filtradas, en orden de tabla
let estado = null;
let arrastrando = false;


function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// Al llegar a un ajuste por un atajo (la ruta de señal): el foco en su control y su fila señalada hasta que lo pierde.
function senalarAjuste(control) {
  const fila = control.closest(".op-fila, .mando") || control;
  control.focus();
  fila.classList.add("senalado");
  control.addEventListener("blur", () => fila.classList.remove("senalado"), { once: true });
}

// Un control no se mueve cuando cambia su texto: guarda, invisibles y en la misma celda de una rejilla, los textos
// que puede llegar a tener (las reservas), así su ancho es siempre el del más largo; encima se ve el que toca.
function textoEstable(el, texto, reservas) {
  const clave = reservas.join("\n");
  let caja = el.querySelector(":scope > .texto-estable");
  if (!caja || caja.dataset.reservas !== clave) {
    caja = document.createElement("span");
    caja.className = "texto-estable";
    caja.dataset.reservas = clave;
    const ver = document.createElement("span");
    ver.className = "ver";
    const huecos = reservas.map((r) => {
      const s = document.createElement("span");
      s.className = "reserva";
      s.setAttribute("aria-hidden", "true");
      s.textContent = r;
      return s;
    });
    caja.append(ver, ...huecos);
    el.replaceChildren(caja); // dentro de el, que conserva su display y sus ::before/::after
  }
  caja.firstChild.textContent = texto;
}
// Lo mismo, en HTML, para las teclas que se pintan con innerHTML.
const htmlEstable = (texto, reservas) =>
  `<span class="texto-estable"><span class="ver">${esc(texto)}</span>${reservas.map((r) => `<span class="reserva" aria-hidden="true">${esc(r)}</span>`).join("")}</span>`;

function tiempo(s) {
  if (!isFinite(s) || s < 0) s = 0;
  const m = Math.floor(s / SEGUNDOS_POR_MINUTO);
  const r = Math.floor(s % SEGUNDOS_POR_MINUTO);
  return `${m}:${String(r).padStart(2, "0")}`;
}

const NOMBRE_CALIDAD_ARCHIVO = { "q-hi": "Alta resolución", "q-cd": "Calidad CD, sin pérdida", "q-lossy": "Con pérdida" };
function marcaFormato(p, extra = "") {
  const q = calidadArchivo(p), texto = esc(formato(p));
  return `<span class="fq ${q}${extra}" title="${texto} · ${NOMBRE_CALIDAD_ARCHIVO[q]}"><span class="tx">${texto}</span></span>`;
}

// Primer hijo de `el` cuyo borde de abajo pasa de `y` (en pantalla). Los hijos van en filas de arriba abajo (la
// rejilla de álbumes): búsqueda binaria, en vez de medirlos todos en cada evento de desplazamiento.
function primeroBajo(el, y) {
  const h = el.children;
  let lo = 0, hi = h.length;
  while (lo < hi) {
    const m = (lo + hi) >> 1;
    if (h[m].getBoundingClientRect().bottom > y) hi = m;
    else lo = m + 1;
  }
  return h[lo] || null;
}

function avisar(texto) {
  const a = $("aviso-flotante");
  a.textContent = texto;
  a.hidden = false;
  clearTimeout(avisar.t);
  avisar.t = setTimeout(() => (a.hidden = true), DURACION_AVISO_MS);
}

// ---------- Biblioteca ----------

let cargaBiblioteca = 0, portadasViejas = false;
// Las portadas en memoria van por id: solo valen (`mismasPortadas`) si no cambió ni se fue ninguna pista.
async function cargarPistas({ mismasPortadas = false } = {}) {
  const pedido = ++cargaBiblioteca;
  portadasViejas ||= !mismasPortadas; // si otra carga adelanta a esta, las limpia ella
  const nuevas = await invoke("pistas");
  if (pedido !== cargaBiblioteca) return;
  pistas = nuevas;
  // Soltar los índices de la biblioteca anterior aunque su vista siga oculta.
  ordenadasDe = porRutaDe = null;
  invalidarBusqueda();
  tablaPistas.invalidar(true);
  porRuta.clear();
  ordenadas = [];
  if (portadasViejas) portadas.limpiar();
  portadasViejas = false;
  if (window.recargarLista) await window.recargarLista();
  if (pedido !== cargaBiblioteca) return;
  dibujarTabla();
  if (window.pintarFormato) window.pintarFormato();
}

// Orden de la biblioteca (teclas en la LCD de arriba, barra-sup.js): por artista o por álbum, ↑ o ↓.
let ordenLib = (() => {
  try {
    const o = JSON.parse(localStorage.getItem("hifi-orden"));
    if (o && (o.por === "artista" || o.por === "album")) return { por: o.por, asc: o.asc !== false };
  } catch (e) { /* sin almacenamiento: el de siempre */ }
  return { por: "artista", asc: true };
})();
const colacion = new Intl.Collator("es", { sensitivity: "base", numeric: true });
const sinThe = (s) => String(s || "").replace(/^the\s+/i, "");
function compararOrden(art1, alb1, art2, alb2) {
  if (art1 === art2 && alb1 === alb2) return 0;
  const porAlbum = ordenLib.por === "album";
  const primero = porAlbum
    ? colacion.compare(alb1 || "", alb2 || "")
    : colacion.compare(sinThe(art1), sinThe(art2));
  if (primero) return ordenLib.asc ? primero : -primero;
  const c = porAlbum
    ? colacion.compare(sinThe(art1), sinThe(art2))
    : colacion.compare(alb1 || "", alb2 || "");
  return ordenLib.asc ? c : -c;
}
function ponerOrdenLib(por) {
  ordenLib = por === ordenLib.por ? { por, asc: !ordenLib.asc } : { por, asc: true };
  try { localStorage.setItem("hifi-orden", JSON.stringify(ordenLib)); } catch (e) { /* no se recuerda */ }
  dibujarTabla();
}

// La biblioteca en el orden elegido (sort es estable: cada álbum conserva el suyo). Se rehace al cambiar la biblioteca
// o el orden.
let ordenadas = [], ordenadasDe = null, ordenadasPor = "";
function pistasOrdenadas() {
  const por = `${ordenLib.por}|${ordenLib.asc}`;
  if (ordenadasDe !== pistas || ordenadasPor !== por) {
    ordenadasDe = pistas;
    ordenadasPor = por;
    ordenadas = [...pistas].sort((x, y) => compararOrden(x.artista_album, x.album, y.artista_album, y.album));
  }
  return ordenadas;
}

function dibujarTabla() {
  // La rejilla trabaja con álbumes y no necesita ordenar todas las pistas.
  visibles = [];
  $("vacia").hidden = pistas.length > 0;
  tablaPistas.invalidar();
  // Primero consola.js decide qué se ve (la rejilla, las canciones que nombra la búsqueda o la tabla entera).
  window.consolaPistas?.();
  tablaPistas.pintar();
}

function filtrarPistas() {
  const base = listaActual ? listaActual.pistas : pistasOrdenadas();
  const palabras = palabrasBusqueda($("buscar").value);
  const filtrar = window.filtroLib?.() || window.formatoLib?.();
  if (!filtrar && !palabras.length) return base;
  const formatos = palabras.length ? lecturaBusqueda(palabras) : [];
  return base.filter(p => (!filtrar || window.pasaFiltroLib(p)) &&
    (!palabras.length || coincideConFormatos(p, palabras, formatos)));
}

// La selección usa posiciones de la lista, incluso si una pista aparece dos veces.
// Las filas fuera de pantalla se pueden retirar sin perderla.
const elegidas = new Set();
function elegirPista(i, varias = false) {
  if (!varias) elegidas.clear();
  if (varias && elegidas.has(i)) elegidas.delete(i);
  else elegidas.add(i);
  for (const tr of $("pistas").querySelectorAll("tr.pista")) {
    tr.classList.toggle("elegida", elegidas.has(Number(tr.dataset.i)));
  }
}

function posicionesElegidas() {
  return [...elegidas].sort((a, b) => a - b);
}

const tablaPistas = (() => {
  const caja = $("tabla-caja"), cuerpo = $("pistas"), tabla = cuerpo.closest("table");
  const claveAlbum = p => JSON.stringify([p.artista_album, p.album]);
  let variosDiscos = null;
  let filas = [], alturas = null, inicio = -1, fin = -1;
  let pendiente = true, historial = false, fuente = 0;
  // Canciones de una búsqueda en la vista de álbumes (consola.js): sin cabeceras de álbum, con su portada en la fila.
  let canciones = false;

  function invalidar(cambioBiblioteca = false) {
    pendiente = true;
    elegidas.clear();
    filas = [];
    alturas = null;
    if (cambioBiblioteca) variosDiscos = null;
  }

  function detectarVariosDiscos() {
    const primero = new Map();
    variosDiscos = new Set();
    for (const p of pistas) {
      const clave = claveAlbum(p), disco = p.disco || 1;
      if (!primero.has(clave)) primero.set(clave, disco);
      else if (primero.get(clave) !== disco) variosDiscos.add(clave);
    }
  }

  // Un número representa una pista. Solo las cabeceras necesitan datos adicionales.
  function prepararFilas() {
    const halladas = window.cancionesHalladas?.();
    canciones = !!halladas;
    visibles = halladas || filtrarPistas();
    if (!listaActual && !variosDiscos) detectarVariosDiscos();
    historial = !canciones && !!listaActual?.historial;
    tabla.classList.toggle("hist", historial);
    tabla.classList.toggle("canciones", canciones);
    tabla.querySelector("th.n").textContent = historial ? "Hora" : canciones ? "" : "#";
    let album = null, disco = null, dia = null;
    filas = [];
    visibles.forEach((p, i) => {
      if (historial) {
        const fecha = diaDe(p.fecha);
        if (fecha !== dia) filas.push({ tipo: "disco", texto: fecha });
        dia = fecha;
      } else if (!listaActual && !canciones) {
        const clave = claveAlbum(p);
        if (clave !== album) {
          album = clave;
          filas.push({ tipo: "album", i, clave });
          disco = null;
        }
        if (variosDiscos.has(clave) && (p.disco || 1) !== disco) {
          disco = p.disco || 1;
          filas.push({ tipo: "disco", texto: `Disco ${disco}` });
        }
      }
      filas.push(i);
    });
    tabla.setAttribute("aria-rowcount", filas.length + 1);
    pendiente = false;
  }

  // La suma acumulada permite ubicar una fila con búsqueda binaria aunque
  // las cabeceras de álbum y disco tengan alturas diferentes.
  function medir(px) {
    fuente = px;
    const alto = {};
    for (const [tipo, em] of Object.entries(canciones ? ALTURA_EM_CANCIONES : ALTURA_EM)) {
      alto[tipo] = Math.ceil(px * em);
      tabla.style.setProperty("--alto-" + tipo, alto[tipo] + "px");
    }
    alturas = new Float64Array(filas.length + 1);
    for (let i = 0; i < filas.length; i++) {
      const tipo = typeof filas[i] === "number" ? "pista" : filas[i].tipo;
      alturas[i + 1] = alturas[i] + alto[tipo];
    }
    inicio = fin = -1;
  }

  function filaEn(y) {
    let a = 0, b = filas.length;
    while (a < b) {
      const medio = (a + b) >>> 1;
      if (alturas[medio + 1] <= y) a = medio + 1;
      else b = medio;
    }
    return a;
  }

  // La portada del disco de una pista, la misma que pinta la rejilla (comparten la miniatura en memoria).
  function miniPortada(p) {
    const a = window.albumDePista?.(p.id), id = a ? window.idPortadaAlbum(a) : p.id;
    return `<canvas class="mini-portada" data-id="${id}" width="${LIENZO_VACIO_PX}" height="${LIENZO_VACIO_PX}" aria-hidden="true"></canvas>`;
  }

  function filaHtml(f, indice) {
    const orden = `aria-rowindex="${indice + 2}"`;
    if (f.tipo === "disco") return `<tr class="disco" ${orden}><td colspan="6"><span>${esc(f.texto)}</span></td></tr>`;
    if (f.tipo === "album") {
      const p = visibles[f.i];
      return `<tr class="album" ${orden}><td colspan="6">${miniPortada(p)}${esc(p.album)} — ${esc(p.artista_album)}</td></tr>`;
    }
    const p = visibles[f];
    if (canciones) return filaCancion(p, f, orden);
    const numero = historial ? horaDe(p.fecha) : listaActual ? f + 1 : p.numero ?? "";
    return `<tr class="pista${elegidas.has(f) ? " elegida" : ""}" ${orden} data-i="${f}" data-id="${p.id}">` +
      `<td class="n">${numero}</td><td>${esc(p.titulo)}</td><td>${esc(p.artista)}</td>` +
      `<td>${esc(p.album)}</td><td class="fmt">${marcaFormato(p)}</td><td class="dur">${tiempo(p.duracion)}</td></tr>`;
  }
  // Una canción hallada, como una pista del tracklist del álbum (.trk): marca (- por oír, √ oída, ● sonando), número y
  // título, y detrás, apagados, su artista y su álbum, el formato y la duración. A la izquierda, la portada de su disco.
  function filaCancion(p, f, orden) {
    const oida = window.pistaOida?.(p.id);
    const q = calidadArchivo(p), fmt = esc(formato(p)), numero = Number.isFinite(p.numero) ? `${String(p.numero).padStart(2, "0")} ` : "";
    return `<tr class="pista${elegidas.has(f) ? " elegida" : ""}" ${orden} data-i="${f}" data-id="${p.id}">` +
      `<td colspan="6"><span class="trk${oida ? " done" : ""}" title="Clic: reproducir">` +
      `<span class="portada-cancion" title="Ver el álbum">${miniPortada(p)}</span><span class="mk"><span>${oida ? "√" : "-"}</span></span><span class="t">${numero}${esc(p.titulo)}</span>` +
      `<span class="de">${esc(p.artista)} · ${esc(p.album)}</span>` +
      `<span class="tf ${q}" title="${fmt} · ${NOMBRE_CALIDAD_ARCHIVO[q]}"><span class="tx">${fmt}</span></span>` +
      `<span class="d">${tiempo(p.duracion)}</span></span></td></tr>`;
  }

  function pintar() {
    if (!window.tablaVisible?.() || !caja.clientHeight) return;
    if (pendiente) prepararFilas();
    const px = parseFloat(getComputedStyle(tabla).fontSize);
    if (!alturas || fuente !== px) medir(px);
    const alto = caja.clientHeight;
    const y = Math.min(caja.scrollTop, Math.max(0, alturas[filas.length] - alto));
    const primera = filaEn(y), ultima = filaEn(y + alto);
    if (inicio >= 0 && (inicio === 0 || primera > inicio + 2) &&
        (fin === filas.length || ultima < fin - 2)) return;
    inicio = Math.max(0, primera - MARGEN_FILAS);
    fin = Math.min(filas.length, ultima + MARGEN_FILAS + 1);
    const html = [];
    const espacio = '<tr class="espacio" aria-hidden="true"><td colspan="6"></td></tr>';
    html.push(espacio);
    for (let i = inicio; i < fin; i++) html.push(filaHtml(filas[i], i));
    html.push(espacio);
    cuerpo.innerHTML = html.join("");
    cuerpo.firstChild.style.height = alturas[inicio] + "px";
    cuerpo.lastChild.style.height = (alturas[filas.length] - alturas[fin]) + "px";
    marcarSonando();
    pintarMiniPortadas();
  }

  // Portadas de las cabeceras de álbum: las que ya estén en memoria, al momento; las demás, en orden, al llegar.
  // Sin portada, el cuadro queda vacío.
  function pintarMiniPortada(lienzo) {
    const lista = portadas.pintar(lienzo, Number(lienzo.dataset.id));
    if (lista) lienzo.classList.add("lista");
    return lista;
  }
  function pintarMiniPortadas() {
    const faltan = [...cuerpo.querySelectorAll("canvas.mini-portada")].filter((c) => !pintarMiniPortada(c));
    portadas.pedirEnOrden(faltan.map((c) => Number(c.dataset.id)), "tabla");
  }
  portadas.alLlegar((id) => {
    for (const c of cuerpo.querySelectorAll(`canvas.mini-portada[data-id="${id}"]`)) pintarMiniPortada(c);
  });

  let solicitud = 0;
  caja.addEventListener("scroll", () => {
    if (!solicitud) solicitud = requestAnimationFrame(() => { solicitud = 0; pintar(); });
  }, { passive: true });
  new ResizeObserver(pintar).observe(caja);
  return { pintar, invalidar, get canciones() { return canciones; } };
})();
window.pintarTablaSiFalta = tablaPistas.pintar;

// Día y hora de una escucha del historial (`fecha` en segundos).
function diaDe(fecha) {
  const d = new Date(fecha * MS_POR_SEGUNDO), hoy = new Date();
  const dias = Math.round((new Date(hoy.getFullYear(), hoy.getMonth(), hoy.getDate()) - new Date(d.getFullYear(), d.getMonth(), d.getDate())) / MS_POR_DIA);
  if (dias === 0) return "Hoy";
  if (dias === 1) return "Ayer";
  return d.toLocaleDateString("es", { weekday: "long", day: "numeric", month: "long", ...(d.getFullYear() !== hoy.getFullYear() ? { year: "numeric" } : {}) });
}
function horaDe(fecha) {
  return new Date(fecha * MS_POR_SEGUNDO).toLocaleTimeString("es", { hour: "2-digit", minute: "2-digit" });
}

// La tabla y el álbum marcan el clic antes de invocar al motor. Un fallo tardío
// solo puede deshacer su propia marca, incluso al pulsar dos veces la misma pista.
function crearMarcaPista(repintar) {
  let pendiente = null, temporizador;
  function limpiar() {
    clearTimeout(temporizador);
    pendiente = null;
  }
  function marcar(id, sonando) {
    const habiaMarca = pendiente !== null;
    limpiar();
    if (id === sonando) {
      if (habiaMarca) repintar();
      return;
    }
    const pedido = { id };
    pendiente = pedido;
    function cancelar() {
      if (pendiente !== pedido) return;
      limpiar();
      repintar();
    }
    temporizador = setTimeout(cancelar, ESPERA_PISTA_MS);
    repintar();
    return cancelar;
  }
  function confirmar(id) {
    if (pendiente && pendiente.id === id) limpiar();
  }
  return { marcar, confirmar, get id() { return pendiente?.id ?? null; } };
}
const marcaTabla = crearMarcaPista(marcarSonando);
function marcarSonando() {
  // por la ruta que suena (la cola puede haberse barajado a medias)
  const p = estado && estado.ruta && estado.reproduccion !== "detenido" ? pistaPorRuta(estado.ruta) : null;
  marcaTabla.confirmar(p?.id);
  const id = marcaTabla.id ?? p?.id;
  for (const tr of $("pistas").querySelectorAll("tr.sonando")) if (Number(tr.dataset.id) !== id) tr.classList.remove("sonando");
  if (id != null) for (const tr of $("pistas").querySelectorAll(`tr.pista[data-id="${id}"]`)) tr.classList.add("sonando");
  // canciones halladas: la que ya sonó pasa a √, como en el álbum
  if (tablaPistas.canciones) {
    for (const trk of $("pistas").querySelectorAll("tr.pista .trk:not(.done)")) {
      if (!window.pistaOida?.(Number(trk.closest("tr").dataset.id))) continue;
      trk.classList.add("done");
      trk.querySelector(".mk > span").textContent = "√";
    }
  }
}

$("pistas").addEventListener("click", (e) => {
  const tr = e.target.closest("tr.pista");
  if (!tr) return;
  // la portada de una canción hallada abre su álbum, como un disco de la rejilla
  const portada = tablaPistas.canciones && e.target.closest(".portada-cancion");
  if (portada && window.verAlbumDePista) return window.verAlbumDePista(Number(tr.dataset.id), portada.getBoundingClientRect());
  const indice = Number(tr.dataset.i);
  const varias = e.ctrlKey || e.metaKey;
  elegirPista(indice, varias);
  if (varias) return;
  // Las canciones de una búsqueda suenan con un clic, como las pistas dentro del álbum (el segundo clic de un doble
  // clic no vuelve a empezarla); en la tabla de Pistas, un clic elige y el doble clic reproduce.
  if (tablaPistas.canciones) {
    if (e.detail <= 1) reproducirFila(tr);
    return;
  }
  const { cola, i } = colaDesde(indice);
  preanalizar(cola, i);
});

// La cola al poner la fila i de la tabla: la propia lista desde ella; una canción hallada en la vista de álbumes suena
// con su álbum, desde ella, como al pulsarla dentro del álbum.
function colaDesde(i) {
  const p = visibles[i], a = tablaPistas.canciones && p ? window.albumDePista?.(p.id) : null;
  const j = a ? a.pistas.indexOf(p) : -1;
  return j >= 0 ? { cola: a.pistas, i: j } : { cola: visibles, i };
}

// La pista elegida (y la de detrás) se mide ya, por si se pone: así empieza
// sin esperar al análisis del preamp automático. El primer clic de un doble
// clic también cuenta.
function preanalizar(cola, i) {
  const ids = cola.slice(i, i + PISTAS_PREANALISIS).map((p) => p.id);
  if (ids.length) invoke("preanalizar", { ids }).catch(() => {});
}

$("pistas").addEventListener("dblclick", (e) => {
  const tr = e.target.closest("tr.pista");
  if (tr && !tablaPistas.canciones) reproducirFila(tr);
});
// Una canción hallada suena al soltar el clic: al apretarlo ya se pide medirla (preamp automático), para que empiece antes.
$("pistas").addEventListener("pointerdown", (e) => {
  const tr = e.button === 0 && tablaPistas.canciones && e.target.closest("tr.pista");
  if (!tr || e.target.closest(".portada-cancion")) return;
  const { cola, i } = colaDesde(Number(tr.dataset.i));
  preanalizar(cola, i);
});
// La fila se marca en el acto y suena con su cola (colaDesde); si el motor no la acepta, se desmarca.
async function reproducirFila(tr) {
  const cancelar = marcaTabla.marcar(Number(tr.dataset.id));
  const { cola, i } = colaDesde(Number(tr.dataset.i));
  if (!(await reproducirDesde(cola, i))) cancelar();
}

// La tabla y el álbum mandan la misma orden y esperan la misma confirmación.
async function reproducirDesde(cola, i, inicio = false) {
  const ids = cola.map(p => p.id);
  const orden = window.colaAleatoria ? window.colaAleatoria(ids, i, inicio) : { ids, indice: i };
  try {
    await invoke("reproducir", orden);
    sondear();
    return true;
  } catch (e) {
    avisar(String(e));
    return false;
  }
}

$("buscar").addEventListener("input", dibujarTabla);

async function escanear() {
  const b = $("btn-escanear");
  b.disabled = true;
  avisar("Escaneando la biblioteca…");
  try {
    const r = await invoke("escanear");
    avisar(`Escaneo terminado: ${r.nuevas} nuevas, ${r.actualizadas} actualizadas, ${r.eliminadas} eliminadas` +
      (r.movidas ? `, ${r.movidas} movidas` : "") +
      (r.duplicadas ? `, ${r.duplicadas} repetidas ocultas` : "") +
      (r.errores.length ? `, ${r.errores.length} con errores` : ""));
    if (r.errores.length) console.warn(r.errores);
    await cargarPistas();
  } catch (e) {
    avisar(String(e));
  } finally {
    b.disabled = false;
  }
}
$("btn-escanear").addEventListener("click", escanear);

// La biblioteca se actualizó sola (biblioteca/vigia.rs). Con un menú del clic derecho abierto se espera a que se
// cierre: sus opciones son de las pistas que se ven.
async function alCambiarBiblioteca({ nuevas, actualizadas, eliminadas, movidas, portadas: otrasPortadas }) {
  const menu = $("menu-pista");
  if (!menu.hidden) {
    await new Promise((cerrado) => {
      const vigia = new MutationObserver(() => {
        if (!menu.hidden) return;
        vigia.disconnect();
        cerrado();
      });
      vigia.observe(menu, { attributeFilter: ["hidden"] });
    });
  }
  await cargarPistas({ mismasPortadas: !actualizadas && !eliminadas && !movidas && !otrasPortadas });
  const partes = [[nuevas, "nueva"], [actualizadas, "actualizada"], [eliminadas, "eliminada"], [movidas, "movida"]]
    .filter(([n]) => n)
    .map(([n, que]) => `${n} ${que}${n === 1 ? "" : "s"}`);
  if (partes.length) avisar(`Biblioteca: ${partes.join(", ")}`);
}
if (window.__TAURI__?.event) {
  window.__TAURI__.event.listen("biblioteca-cambio", (e) => alCambiarBiblioteca(e.payload).catch((error) => avisar(String(error))));
}

// ---------- Carpetas ----------

const casillaVigilancia = $("vigilar-carpetas");
casillaVigilancia.addEventListener("change", async () => {
  try {
    await invoke("vigilancia_definir", { activa: casillaVigilancia.checked });
  } catch (e) {
    casillaVigilancia.checked = !casillaVigilancia.checked;
    avisar(String(e));
  }
});

async function dibujarCarpetas() {
  casillaVigilancia.checked = await invoke("vigilancia_obtener");
  const lista = await invoke("carpetas");
  $("lista-carpetas").innerHTML = lista.length
    ? lista.map((c) => `<li><span>${esc(c)}</span><button class="it quiet" data-ruta="${esc(c)}" title="Quitar">✕</button></li>`).join("")
    : `<li class="vacio">Todavía no hay carpetas.</li>`;
}

async function agregarCarpeta() {
  try {
    const ruta = await invoke("agregar_carpeta");
    if (ruta) {
      await dibujarCarpetas();
      await escanear();
    }
  } catch (e) {
    avisar(String(e));
  }
}

// Las carpetas están en Opciones: se leen al abrirlas.
$("btn-opciones").addEventListener("click", dibujarCarpetas);
$("btn-primera").addEventListener("click", agregarCarpeta);
$("btn-agregar").addEventListener("click", agregarCarpeta);
$("lista-carpetas").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-ruta]");
  if (!b) return;
  await invoke("quitar_carpeta", { ruta: b.dataset.ruta });
  await dibujarCarpetas();
  await escanear();
});

// ---------- Dispositivos ----------

// La lista se lee al arrancar y otra vez, en segundo plano, cada vez que se abre el menú Salida (consola.js): el
// menú sale al instante con la que había y, si algo cambió (un DAC enchufado), se repinta. Devuelve si cambió.
let dispositivosHtml = null, eleccionesSalida = 0;
async function cargarDispositivos() {
  const eleccion = eleccionesSalida;
  const lista = await invoke("listar_dispositivos");
  // En modo sistema el motor usa la salida en compartido: se muestra la elegida.
  const actual = (await invoke("dispositivo_elegido").catch(() => null)) || (await invoke("estado")).dispositivo;
  const sel = $("dispositivo");
  let html = lista
    .map((d) => `<option value="${esc(d.id)}" data-api="${esc(d.api)}" data-excl="${d.exclusivo ? 1 : 0}">${esc(d.nombre)}</option>`)
    .join("");
  if (actual && !lista.some((d) => d.id === actual)) html = `<option value="${esc(actual)}">${esc(actual)} (no disponible)</option>` + html;
  // Si se eligió otra salida mientras se leía la lista, manda lo que se eligió.
  const elegida = eleccion === eleccionesSalida ? actual : sel.value;
  if (html === dispositivosHtml && sel.value === elegida) return false;
  dispositivosHtml = html;
  sel.innerHTML = html;
  sel.value = elegida;
  return true;
}
window.refrescarDispositivos = cargarDispositivos;

$("dispositivo").addEventListener("change", async (e) => {
  eleccionesSalida++;
  // El nombre y la API van con el perfil de escucha de esa salida (su EQ).
  const o = e.target.selectedOptions[0];
  await invoke("elegir_dispositivo", { id: e.target.value, nombre: o ? o.textContent : null, api: (o && o.dataset.api) || null });
  cargarVolumen();
  setTimeout(pintarAtenuador, VOLUMEN_MS.repintado);
});

// ---------- Transporte ----------

$("btn-play").addEventListener("click", async () => {
  if (!estado || estado.reproduccion === "detenido") {
    // En la pantalla de reproducción suena el álbum que se ve (consola.js).
    if (window.consolaReproducir && (await window.consolaReproducir())) return;
    if (!visibles.length) visibles = filtrarPistas();
    const elegida = posicionesElegidas()[0];
    if (elegida != null) {
      const { cola, i } = colaDesde(elegida);
      await reproducirDesde(cola, i);
    } else if (visibles.length) await reproducirDesde(visibles, 0, true);
  } else if (estado.reproduccion === "pausado") {
    await invoke("continuar");
    sondear();
  } else {
    await invoke("pausar");
    sondear();
  }
});
$("btn-siguiente").addEventListener("click", () => invoke("siguiente").then(sondear));
$("btn-anterior").addEventListener("click", () => invoke("anterior").then(sondear));
// Teclas multimedia y panel de Windows: pausa, siguiente… van directas al motor; «Reproducir» con todo detenido
// llega aquí, porque qué empezar lo decide la interfaz, igual que con su botón.
if (window.__TAURI__ && window.__TAURI__.event) {
  window.__TAURI__.event.listen("multimedia-reproducir", () => {
    if (!estado || estado.reproduccion === "detenido") $("btn-play").click();
  });
}

// Reloj: clic para alternar entre tiempo transcurrido y restante (se recuerda).
let relojRestante = false;
try { relojRestante = localStorage.getItem("acracia.reloj") === "restante"; } catch {}
function pintarReloj(pos, dur) {
  $("pos").textContent = relojRestante && dur ? `−${tiempo(Math.max(0, dur - pos))}` : tiempo(pos);
}
window.pintarReloj = pintarReloj;
$("pos").closest(".clock").title = "Clic: transcurrido / restante";
$("pos").closest(".clock").addEventListener("click", () => {
  relojRestante = !relojRestante;
  try { localStorage.setItem("acracia.reloj", relojRestante ? "restante" : "transcurrido"); } catch {}
  if (estado) {
    const dur = estado.duracion || 0;
    pintarReloj(estado.reproduccion !== "detenido" ? estado.posicion : 0, estado.reproduccion !== "detenido" ? dur : 0);
  }
});

// Barra de tareas y bandeja: «Título — Artista» de lo que suena.
let tituloVentana = null;
function ponerTituloVentana(texto) {
  if (texto === tituloVentana) return;
  tituloVentana = texto;
  document.title = texto ? `${texto} · Acracia` : "Acracia";
  invoke("ventana_titulo", { texto }).catch(() => {});
}

const barra = $("barra");
barra.addEventListener("input", () => {
  arrastrando = true;
  if (estado && estado.duracion) pintarReloj((barra.value / barra.max) * estado.duracion, estado.duracion);
});
barra.addEventListener("change", async () => {
  if (estado && estado.duracion) await invoke("buscar", { segundos: (barra.value / barra.max) * estado.duracion }).then(sondear);
  arrastrando = false;
});

document.addEventListener("keydown", (e) => {
  if (["INPUT", "SELECT", "BUTTON", "TEXTAREA"].includes(e.target.tagName)) return;
  if (e.code === "Space") {
    e.preventDefault();
    $("btn-play").click();
  } else if (e.code === "KeyC" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.repeat && window.peqAlternarAB) {
    // Comparación A/B del PEQ con el volumen igualado.
    e.preventDefault();
    window.peqAlternarAB();
  }
});
// C mantenida: al soltarla (o si la ventana pierde el foco con ella pulsada) vuelve lo de antes.
document.addEventListener("keyup", (e) => { if (e.code === "KeyC" && window.peqSoltarAB) window.peqSoltarAB(); });
window.addEventListener("blur", () => { if (window.peqSoltarAB) window.peqSoltarAB(); });

// ---------- Estado ----------

// Pista de una ruta (cada sondeo): un índice que se rehace cuando cambia la biblioteca, en vez de recorrerla entera.
let porRuta = new Map(), porRutaDe = null;
function pistaPorRuta(ruta) {
  if (porRutaDe !== pistas) {
    porRutaDe = pistas;
    porRuta = new Map();
    for (const p of pistas) porRuta.set(p.ruta, p);
  }
  return porRuta.get(ruta);
}

// La ventanita de la ruta de señal la pinta ruta.js (esquema por zonas en la LCD). Cerrada no se pinta: se pinta
// al abrirla (consola.js).
function dibujarSenal(r) {
  if (typeof pintarRuta === "function" && !$("sigPop").hidden) pintarRuta(r);
}

// ---------- Ajustes de la salida ----------

// Últimas opciones leídas del motor: se reenvían enteras para no perder
// campos que esta pantalla no muestra.
let opcionesSalida = {};

function mostrarFase() {
  // El filtro solo importa con una frecuencia de salida fija.
  $("fase-remuestreo").disabled = !$("frecuencia-fija").value;
  // Solo se miden álbumes con el preamp por álbum.
  $("nucleos-analisis").disabled = !$("preamp-album").checked;
}

// Núcleos que se pueden elegir para medir los álbumes (audio/carga.rs): de uno en adelante, doblando, y todos
// los del equipo; también el guardado si no está (opciones traídas de otro equipo).
function llenarNucleos(elegido) {
  const total = navigator.hardwareConcurrency || 1;
  const valores = new Set([total]);
  for (let n = 1; n < total; n *= 2) valores.add(n);
  if (elegido) valores.add(elegido);
  const nombre = (n) => (n === total ? `Todos (${n} núcleos)` : n === 1 ? "1 núcleo" : `${n} núcleos`);
  const sel = $("nucleos-analisis");
  sel.replaceChildren(new Option("Automático", ""), ...[...valores].sort((a, b) => a - b).map((n) => new Option(nombre(n), String(n))));
  sel.value = elegido ? String(elegido) : "";
}

async function cargarSalida() {
  const o = await invoke("salida_obtener");
  opcionesSalida = o;
  $("resolucion-dac").value = o.resolucion_dac == null ? "" : String(o.resolucion_dac);
  $("conformado").checked = !!o.conformado;
  $("sobremuestreo").checked = !!o.sobremuestreo;
  $("preamp-album").checked = o.preamp_album !== false;
  llenarNucleos(o.nucleos_analisis);
  $("frecuencia-fija").value = o.frecuencia_fija == null ? "" : String(o.frecuencia_fija);
  $("fase-remuestreo").value = o.fase_remuestreo || "minima";
  $("salida-dsd").value = o.dsd || "dop";
  mostrarFase();
}

async function guardarSalida() {
  const v = $("resolucion-dac").value;
  const f = $("frecuencia-fija").value;
  const n = $("nucleos-analisis").value;
  mostrarFase();
  try {
    // Lo más reciente (los perfiles de escucha también cambian la salida).
    opcionesSalida = await invoke("salida_obtener").catch(() => opcionesSalida);
    opcionesSalida = await invoke("salida_definir", {
      opciones: {
        ...opcionesSalida,
        resolucion_dac: v ? Number(v) : null,
        conformado: $("conformado").checked,
        sobremuestreo: $("sobremuestreo").checked,
        preamp_album: $("preamp-album").checked,
        nucleos_analisis: n ? Number(n) : null,
        frecuencia_fija: f ? Number(f) : null,
        fase_remuestreo: $("fase-remuestreo").value,
        dsd: $("salida-dsd").value,
      },
    });
  } catch (e) {
    avisar(String(e));
  }
}
$("btn-diagnostico").addEventListener("click", async () => {
  const b = $("btn-diagnostico");
  const t = $("texto-diagnostico");
  b.disabled = true;
  t.textContent = "Probando la salida con silencio digital. Tarda unos segundos…";
  $("dialogo-diagnostico").showModal();
  try {
    t.textContent = await invoke("diagnostico_salida");
  } catch (e) {
    t.textContent = String(e);
  } finally {
    b.disabled = false;
  }
});
$("btn-cerrar-diagnostico").addEventListener("click", () => $("dialogo-diagnostico").close());
$("btn-copiar-diagnostico").addEventListener("click", async () => {
  const t = $("texto-diagnostico");
  try {
    await navigator.clipboard.writeText(t.textContent);
    avisar("Informe copiado");
  } catch (_) {
    // Sin permiso de portapapeles: dejar el texto seleccionado para Ctrl+C.
    const r = document.createRange();
    r.selectNodeContents(t);
    const s = getSelection();
    s.removeAllRanges();
    s.addRange(r);
  }
});
$("resolucion-dac").addEventListener("change", guardarSalida);
$("conformado").addEventListener("change", guardarSalida);
$("sobremuestreo").addEventListener("change", guardarSalida);
$("preamp-album").addEventListener("change", guardarSalida);
$("nucleos-analisis").addEventListener("change", guardarSalida);
$("frecuencia-fija").addEventListener("change", guardarSalida);
$("fase-remuestreo").addEventListener("change", guardarSalida);
$("salida-dsd").addEventListener("change", guardarSalida);

// Sondeo más lento en pausa y en segundo plano.
function textoSiCambio(id, valor) {
  const el = $(id);
  if (el.textContent !== valor) el.textContent = valor;
}
let sondeoT = 0, sondeando = false, otraVez = false;
// Entre una pista y la siguiente el motor ya suena pero aún no dice cuál (abre la pista o la salida). Ese instante
// no se enseña: la interfaz tomaría lo que suena por algo de fuera de la biblioteca y por un momento perdería el
// álbum, el título y el color de la portada.
let cambioDesde = 0;
function cambiandoDePista(e) {
  if (e.reproduccion === "detenido" || e.ruta || e.error || e.dac === "perdido") {
    cambioDesde = 0;
    return false;
  }
  const ahora = performance.now();
  if (!cambioDesde) cambioDesde = ahora;
  return ahora - cambioDesde < CAMBIO_PISTA_MAX_MS;
}
// Tras una orden (reproducir, siguiente, buscar…) se mira el estado en el acto, sin esperar al próximo sondeo; si
// hay uno en camino, se repite en cuanto vuelva (el que estaba en camino puede ser de antes de la orden).
async function sondear() {
  clearTimeout(sondeoT);
  if (sondeando) {
    otraVez = true;
    return;
  }
  sondeando = true;
  let espera = null;
  try {
    const e = await invoke("estado");
    if (cambiandoDePista(e)) espera = SONDEO_MS.cambio;
    else mostrarEstado(e);
  } catch (err) {
    console.error(err);
  }
  sondeando = false;
  if (otraVez) {
    otraVez = false;
    espera = 0;
  }
  if (espera == null) {
    const normal = estado?.reproduccion === "reproduciendo" ? SONDEO_MS.reproduciendo : SONDEO_MS.reposo;
    espera = window.ventanaVisible() ? normal : SONDEO_MS.oculta;
  }
  sondeoT = setTimeout(sondear, espera);
}
window.sondearYa = sondear;
function mostrarEstado(e) {
  window.avisarCachePreamp?.(e.preamp_no_cabe);
  const cambioPista = !estado || estado.ruta !== e.ruta || estado.reproduccion !== e.reproduccion || estado.indice !== e.indice;
  // Desconexión en caliente del DAC: avisos al cambiar de estado.
  const dacAntes = estado ? estado.dac : "conectado";
  if (e.dac !== dacAntes) {
    if (e.dac === "perdido") avisar("DAC desconectado: reproducción en pausa");
    else if (e.dac === "reconectado") avisar("DAC reconectado: pulsa F5 para seguir");
    if (e.dac !== "perdido") cargarVolumen();
  }
  estado = e;
  const p = e.ruta ? pistaPorRuta(e.ruta) : null;
  const activo = e.reproduccion !== "detenido";
  textoSiCambio("titulo", activo && p ? p.titulo : activo && e.ruta ? e.ruta.split(/[\\/]/).pop() : "Nada en reproducción");
  textoSiCambio("artista", activo && p ? `${p.artista} — ${p.album}` : "");
  const dur = e.duracion || (p && p.duracion) || 0;
  if (!arrastrando) {
    pintarReloj(activo ? e.posicion : 0, activo ? dur : 0);
    barra.value = activo && dur ? Math.min(1, e.posicion / dur) * barra.max : 0;
  }
  textoSiCambio("dur", tiempo(activo ? dur : 0));
  const tit = $("titulo").textContent, art = activo && p ? p.artista : "";
  ponerTituloVentana(activo ? (art ? `${tit} — ${art}` : tit) : "");
  dibujarSenal(activo ? e.ruta_senal : null);
  $("verificada").hidden = !e.verificacion_anterior;
  textoSiCambio("verificada", e.verificacion_anterior ? `Pista anterior: ${e.verificacion_anterior}` : "");
  const textoError = e.dac === "reconectado" ? "El DAC volvió. Pulsa F5 para seguir donde se quedó." : e.error || "";
  $("error").hidden = !textoError;
  textoSiCambio("error", textoError);
  if (cambioPista) {
    marcarSonando();
    // La pista de antes ya pudo entrar en el historial (biblioteca.js).
    if (listaActual && listaActual.historial && window.recargarHistorial) window.recargarHistorial();
  }
  if (window.peqAlSondear) window.peqAlSondear(e);
  if (window.consolaAlSondear) window.consolaAlSondear(e, p);
}

// ---------- Arranque ----------

(async function iniciar() {
  try {
    await Promise.all([cargarPistas(), cargarDispositivos(), cargarSalida()]);
  } catch (e) {
    avisar(String(e));
  }
  await sondear();
  if (estado && estado.reproduccion === "pausado" && estado.dac === "conectado" && estado.cola) avisar("Cola recuperada: F5 para seguir");
})();

// ---------- Volumen por hardware del DAC (§4e) ----------

// El volumen se cambia en el propio DAC (IAudioEndpointVolume en Windows,
// mezclador ALSA en Linux): las muestras no se tocan y la reproducción sigue
// siendo bit-perfect. Si el DAC no tiene volumen por hardware se dice y no se
// ofrece nada: no hay volumen digital. Al arrancar no se cambia: se lee.

let volumen = null;        // último estado leído del aparato
let volUltimo = null;      // último nivel pedido (o leído)
let volOcupado = false;    // hay un cambio en curso
let volPendiente = null;   // cambio pedido mientras había otro en curso
let volArrastrando = false;
let volPreguntando = false;

// Nota bajo los volúmenes del menú de Salida, solo con la salida en compartido. En exclusivo su hueco se guarda
// (invisible) para que la lista de salidas, encima, no se mueva al cambiar de modo.
function pintarAvisoVolumen() {
  const aviso = $("aviso-volumen");
  aviso.classList.toggle("sin-nota", !(estado && estado.salida_compartida));
  if (aviso.textContent !== AVISO_VOLUMEN_COMPARTIDO) aviso.textContent = AVISO_VOLUMEN_COMPARTIDO;
}

function textoNivel(v, n) {
  if (!v.en_db) return `${Math.round(n)} / ${Math.round(v.maximo)}`;
  const signo = n <= -UMBRAL_SIGNO_DB ? "−" : n >= UMBRAL_SIGNO_DB ? "+" : "";
  return `${signo}${Math.abs(n).toFixed(1)} dB`;
}

function primeraFrase(t) {
  const m = String(t || "").match(/^.*?[.:](\s|$)/);
  return (m ? m[0] : String(t || "")).trim().replace(/:$/, ".");
}

// Paso VOLUMEN de la ruta de señal (null en las salidas de prueba).
function pasoVolumen() {
  const v = volumen;
  if (!v || !estado || /^(simulado|archivo:)/.test(estado.dispositivo || "")) return null;
  const aten = estado.salida_compartida && estado.atenuador_db < 0
    ? `Volumen del reproductor ${textoNivel({ en_db: true }, estado.atenuador_db)} en 64 bits, antes del mezclador` : null;
  if (!v.hardware) {
    if (aten) return { etapa: "VOLUMEN", detalle: aten };
    return { etapa: "VOLUMEN", detalle: `${primeraFrase(v.motivo)} El reproductor no aplica volumen digital.`, clase: "vol-no" };
  }
  const partes = [`En el DAC, por hardware · ${textoNivel(v, v.nivel)}`];
  if (aten) partes.unshift(aten);
  if (v.silencio) partes.push("silenciado");
  if (v.asio) partes.push(`control de «${v.nombre}»`);
  if (!aten) partes.push("las muestras no se tocan");
  return { etapa: "VOLUMEN", detalle: partes.join(" · ") };
}

// Relleno de las barras de volumen del menú de Salida (de la izquierda al valor).
function rellenoVol(entrada) {
  const min = Number(entrada.min), max = Number(entrada.max);
  const p = max > min ? Math.min(POR_CIENTO, Math.max(0, ((Number(entrada.value) - min) / (max - min)) * POR_CIENTO)) : 0;
  entrada.style.setProperty("--p", `${p}%`);
}
for (const id of ["vol-nivel", "aten-nivel"]) $(id).addEventListener("input", (e) => rellenoVol(e.target));

function pintarVolumen(v) {
  volumen = v;
  const caja = $("volumen");
  const des = $("vol-nivel");
  // la fila del DAC solo existe si su driver deja a Windows mover el volumen por hardware
  caja.hidden = !v || !v.hardware;
  if (!v) return;
  caja.classList.toggle("sin-hw", !v.hardware);
  caja.classList.toggle("silenciado", !!v.silencio);
  const sil = $("vol-silencio");
  if (v.hardware) {
    const lo = v.en_db ? Math.min(v.nivel, Math.max(v.minimo, v.maximo - RANGO_ATENUADOR_DB)) : v.minimo;
    des.min = String(lo);
    des.max = String(v.maximo);
    des.step = v.en_db ? String(v.paso >= PASO_MINIMO_VOLUMEN_DB ? v.paso : PASO_MINIMO_VOLUMEN_DB) : "1";
    if (!volArrastrando && !volOcupado && !volPreguntando) {
      des.value = String(v.nivel);
      rellenoVol(des);
      volUltimo = v.nivel;
      $("vol-valor").textContent = textoNivel(v, v.nivel);
    }
    caja.title = `Volumen del DAC, por hardware (${v.via}: ${v.nombre}). Sigue siendo bit-perfect. Rueda: ±1 dB.`;
    sil.disabled = v.silencio == null;
    sil.title = v.silencio == null ? "El DAC no tiene silencio por hardware" : v.silencio ? "Quitar el silencio del DAC" : "Silenciar en el DAC";
  } else {
    $("vol-valor").textContent = "Sin volumen por hardware";
    caja.title = `${v.motivo || ""}`;
    sil.disabled = true;
    sil.title = v.motivo || "";
  }
  pintarAvisoVolumen();
  pintarEnlaceAsio(v.asio);
}

function pintarEnlaceAsio(a) {
  $("volumen-asio").hidden = !a;
  if (!a) return;
  const sel = $("volumen-asio-salida");
  if (document.activeElement === sel) return;
  const sugerido = a.candidatos.find((c) => c.sugerido && (!a.elegido ? c.id === a.enlazado : true));
  const opciones = [
    `<option value="">Automático${!a.elegido && a.enlazado && sugerido ? ` (${esc(sugerido.nombre)})` : " (no se encontró)"}</option>`,
    ...a.candidatos.map((c) => `<option value="${esc(c.id)}">${esc(c.nombre)}</option>`),
    `<option value="ninguno">Ninguna: lo ajusto en el DAC</option>`,
  ];
  const html = opciones.join("");
  if (sel.dataset.html !== html) {
    sel.innerHTML = html;
    sel.dataset.html = html;
  }
  sel.value = a.elegido ? a.enlazado || "ninguno" : "";
}

$("volumen-asio-salida").addEventListener("change", async (e) => {
  try {
    pintarVolumen(await invoke("volumen_enlazar_asio", { id: e.target.value }));
  } catch (err) {
    avisar(String(err));
  }
});

async function cargarVolumen() {
  if (volOcupado || volArrastrando || volPreguntando) return;
  try {
    pintarVolumen(await invoke("volumen_obtener"));
  } catch (e) {
    console.error(e);
  }
}

async function pedirVolumen(cambio) {
  if (volOcupado) {
    volPendiente = { ...volPendiente, ...cambio };
    return;
  }
  volOcupado = true;
  try {
    const v = await invoke("volumen_definir", { nivel: cambio.nivel ?? null, silencio: cambio.silencio ?? null });
    volOcupado = false;
    if (!volPendiente) pintarVolumen(v);
    else volumen = v;
  } catch (e) {
    volOcupado = false;
    volPendiente = null;
    avisar(String(e));
    cargarVolumen();
  }
  if (volPendiente) {
    const p = volPendiente;
    volPendiente = null;
    pedirVolumen(p);
  }
}

function preguntarSubidaDac(antes, despues) {
  return preguntarSubida(`Esto subiría el volumen del DAC <b>${(despues - antes).toFixed(1)} dB</b> de golpe ` +
    `(de ${esc(textoNivel(volumen, antes))} a ${esc(textoNivel(volumen, despues))}).`);
}

// Pide un nivel. Una subida de 6 dB o más de una vez (clic en la barra,
// Re Pág) pide confirmación; arrastrar sube poco a poco y no pregunta.
async function nivelPedido(n) {
  if (!volumen || !volumen.hardware) return;
  const desde = volUltimo ?? volumen.nivel;
  if (volumen.en_db && n - desde >= UMBRAL_SUBIDA_DB) {
    volPreguntando = true;
    const ok = await preguntarSubidaDac(desde, n);
    volPreguntando = false;
    if (!ok) {
      $("vol-nivel").value = String(desde);
      rellenoVol($("vol-nivel"));
      $("vol-valor").textContent = textoNivel(volumen, desde);
      volArrastrando = false;
      return;
    }
  }
  volUltimo = n;
  $("vol-valor").textContent = textoNivel(volumen, n);
  pedirVolumen({ nivel: n });
}

$("vol-nivel").addEventListener("input", (e) => {
  if (volPreguntando) return;
  volArrastrando = true;
  nivelPedido(Number(e.target.value));
});
$("vol-nivel").addEventListener("change", () => {
  volArrastrando = false;
});
$("volumen").addEventListener("wheel", (e) => {
  if (!volumen || !volumen.hardware || volPreguntando) return;
  e.preventDefault();
  const paso = volumen.en_db ? Math.max(1, volumen.paso) : 1;
  const base = volUltimo ?? volumen.nivel;
  const n = Math.min(volumen.maximo, Math.max(volumen.minimo, base + (e.deltaY < 0 ? paso : -paso)));
  $("vol-nivel").value = String(n);
  rellenoVol($("vol-nivel"));
  nivelPedido(n);
}, { passive: false });
$("vol-silencio").addEventListener("click", () => {
  if (!volumen || volumen.silencio == null) return;
  pedirVolumen({ silencio: !volumen.silencio });
});

// ---------- Atenuador del reproductor ----------
// Baja la señal en el propio reproductor (64 bits, en rampa). Solo actúa con la salida en compartido: en
// exclusivo las muestras no se tocan y el control queda apagado. Subir 6 dB o más de golpe pide confirmación.
let atenUltimo = null, atenArrastrando = false, atenPreguntando = false, atenT = 0;
function pintarAtenuador() {
  if (!estado) return;
  const activo = !!estado.salida_compartida;
  const caja = $("atenuador"), des = $("aten-nivel");
  caja.classList.toggle("apagado", !activo);
  des.disabled = !activo;
  caja.title = activo
    ? "Volumen del reproductor: baja la señal antes del mezclador de Windows. Rueda del ratón: ±1 dB."
    : "Solo en compartido. En exclusivo, el volumen va en el DAC o el amplificador.";
  if (!atenArrastrando && !atenPreguntando && atenUltimo == null) {
    des.value = String(estado.atenuador_db);
    rellenoVol(des);
    $("aten-valor").textContent = textoNivel({ en_db: true }, estado.atenuador_db);
  }
  pintarAvisoVolumen();
}
// Aviso antes de una subida brusca de volumen (DAC, atenuador o PEQ). `texto` es HTML ya
// escapado. Con `tipo` "peq" sale además el consejo de debajo. Resuelve true si se acepta.
// Si ya hay un aviso abierto, este se da por no aceptado (nunca se sube sin confirmar).
function preguntarSubida(texto, tipo) {
  const d = $("dialogo-volumen");
  if (d.open) return Promise.resolve(false);
  if (tipo) d.dataset.tipo = tipo;
  else delete d.dataset.tipo;
  $("volumen-consejo").hidden = tipo !== "peq";
  $("volumen-texto").innerHTML = texto;
  return new Promise((resolver) => {
    const cerrar = (ok) => {
      $("volumen-aplicar").onclick = $("volumen-cancelar").onclick = d.oncancel = null;
      d.close();
      resolver(ok);
    };
    $("volumen-aplicar").onclick = () => cerrar(true);
    $("volumen-cancelar").onclick = () => cerrar(false);
    d.oncancel = (e) => { e.preventDefault(); cerrar(false); };
    d.showModal();
    $("volumen-cancelar").focus();
  });
}
async function atenuadorPedido(n) {
  if (!estado || !estado.salida_compartida) return;
  const desde = atenUltimo ?? estado.atenuador_db;
  if (n - desde >= UMBRAL_SUBIDA_DB) {
    atenPreguntando = true;
    const nivel = (x) => esc(textoNivel({ en_db: true }, x));
    const ok = await preguntarSubida(`Esto subiría el volumen <b>${(n - desde).toFixed(1)} dB</b> de golpe (de ${nivel(desde)} a ${nivel(n)}).`);
    atenPreguntando = false;
    if (!ok) {
      $("aten-nivel").value = String(desde);
      rellenoVol($("aten-nivel"));
      $("aten-valor").textContent = textoNivel({ en_db: true }, desde);
      atenArrastrando = false;
      return;
    }
  }
  atenUltimo = n;
  $("aten-valor").textContent = textoNivel({ en_db: true }, n);
  try {
    const db = await invoke("atenuador_definir", { db: n });
    if (estado) estado.atenuador_db = db;
  } catch (e) {
    avisar(String(e));
  }
  // el estado del motor tarda un momento en reflejarlo: hasta entonces manda lo pedido
  clearTimeout(atenT);
  atenT = setTimeout(() => { atenUltimo = null; }, VOLUMEN_MS.aviso);
}
$("aten-nivel").addEventListener("input", (e) => {
  if (atenPreguntando) return;
  atenArrastrando = true;
  atenuadorPedido(Number(e.target.value));
});
$("aten-nivel").addEventListener("change", () => { atenArrastrando = false; });
$("atenuador").addEventListener("wheel", (e) => {
  if (!estado || !estado.salida_compartida || atenPreguntando) return;
  e.preventDefault();
  const base = atenUltimo ?? estado.atenuador_db;
  const nivel = $("aten-nivel"), paso = e.deltaY < 0 ? PASO_RUEDA_ATENUADOR_DB : -PASO_RUEDA_ATENUADOR_DB;
  const n = Math.min(Number(nivel.max), Math.max(Number(nivel.min), base + paso));
  nivel.value = String(n);
  rellenoVol(nivel);
  atenuadorPedido(n);
}, { passive: false });

// Se vuelve a leer cada segundo: el volumen también cambia desde Windows,
// desde el propio DAC o desde otro programa.
// (Oculta o minimizada, cada 5 s: el motor ya vigila el volumen por su cuenta.)
let volumenT = 0;
function sondearVolumen() {
  clearTimeout(volumenT);
  cargarVolumen().finally(() => {
    pintarAtenuador();
    clearTimeout(volumenT);
    const espera = window.ventanaVisible() ? VOLUMEN_MS.visible : VOLUMEN_MS.oculta;
    volumenT = setTimeout(sondearVolumen, espera);
  });
}
sondearVolumen();
// Al volver a verse la ventana, todo al día enseguida.
window.addEventListener("ventana-visible", () => { sondear(); sondearVolumen(); });
