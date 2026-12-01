// Interfaz del reproductor. Sin framework: llama a los comandos Tauri con
// invoke y consulta el estado del motor cada 250 ms.
"use strict";

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

// La ventana nunca se desplaza entera: solo la biblioteca, el PEQ y el
// lateral tienen barra propia. Si el foco o un scrollIntoView intentan mover
// la página (body tiene overflow: hidden, pero eso no lo impide), se deshace
// para que la barra superior y el transporte no se salgan de su sitio.
window.addEventListener("scroll", () => {
  if (window.scrollX || window.scrollY) window.scrollTo(0, 0);
});
const $ = (id) => document.getElementById(id);

let pistas = [];       // biblioteca completa
let listaActual = null; // lista de reproducción abierta ({id, nombre, pistas}) o null (biblioteca.js)
let visibles = [];     // pistas filtradas, en orden de tabla
let cola = [];         // ids enviados al motor
let estado = null;
let arrastrando = false;
let portadaDe = null;


function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function tiempo(s) {
  if (!isFinite(s) || s < 0) s = 0;
  const m = Math.floor(s / 60);
  const r = Math.floor(s % 60);
  return `${m}:${String(r).padStart(2, "0")}`;
}

// Formato de un archivo como en la pantalla: «FLAC 16/44.1», «ALAC 24/96»,
// «MP3». Un M4A con bits es ALAC (sin pérdida); sin ellos, AAC.
const CON_PERDIDA = new Set(["MP3", "OGG", "OPUS", "MPC", "WMA", "AAC", "MP2"]);
function nombreFormato(p) {
  const f = String(p.formato || "").toUpperCase();
  if (f === "M4A" || f === "MP4") return p.bits ? "ALAC" : "AAC";
  return f || "?";
}
function formato(p) {
  const f = nombreFormato(p);
  if (CON_PERDIDA.has(f) || !p.bits || !p.frecuencia) return f;
  return `${f} ${p.bits}/${+(p.frecuencia / 1000).toFixed(1)}`;
}
// Calidad del archivo en tres segmentos: 3 alta resolución, 2 CD, 1 con pérdida.
function calidadArchivo(p) {
  if (!p) return "q-cd";
  if (CON_PERDIDA.has(nombreFormato(p))) return "q-lossy";
  return (p.bits || 0) >= 24 || (p.frecuencia || 0) > 48000 ? "q-hi" : "q-cd";
}
const NOMBRE_CALIDAD_ARCHIVO = { "q-hi": "Alta resolución", "q-cd": "Calidad CD, sin pérdida", "q-lossy": "Con pérdida" };
function marcaFormato(p, extra = "") {
  const q = calidadArchivo(p);
  return `<span class="fq ${q}${extra}" title="${esc(formato(p))} · ${NOMBRE_CALIDAD_ARCHIVO[q]}"><span class="tx">${esc(formato(p))}</span></span>`;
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
  avisar.t = setTimeout(() => (a.hidden = true), 3500);
}

// ---------- Biblioteca ----------

async function cargarPistas() {
  pistas = await invoke("pistas");
  if (window.recargarLista) await window.recargarLista();
  dibujarTabla();
}

// Búsqueda: todas las palabras deben aparecer, sin distinguir mayúsculas ni
// acentos («cafe» encuentra «Café»).
function normalizar(s) {
  return String(s ?? "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

function coincide(p, palabras) {
  if (p._texto == null) p._texto = normalizar(`${p.titulo} ${p.artista} ${p.album} ${p.artista_album}`);
  return palabras.every((w) => p._texto.includes(w));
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
  const a = colacion.compare(sinThe(art1), sinThe(art2)), b = colacion.compare(alb1 || "", alb2 || "");
  const c = ordenLib.por === "album" ? b || a : a || b;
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
  // Se muestra la biblioteca entera o la lista abierta, filtrada por la búsqueda.
  // …y por artista o género si se eligió en el menú «Biblioteca ▾» (consola.js)
  // En la biblioteca, los álbumes en el orden elegido: se ordena la biblioteca una vez (no en cada letra que se teclea)
  // y filtrar conserva ese orden.
  const base = (listaActual ? listaActual.pistas : pistasOrdenadas()).filter((p) => !window.pasaFiltroLib || window.pasaFiltroLib(p));
  const palabras = normalizar($("buscar").value).split(/\s+/).filter(Boolean);
  visibles = palabras.length ? base.filter((p) => coincide(p, palabras)) : base;
  $("vacia").hidden = pistas.length > 0;
  // La tabla (miles de filas) solo se escribe si se ve; si no, al enseñarla (consola.js llama a pintarTablaSiFalta).
  // Así teclear en la búsqueda con la rejilla de álbumes delante no rehace también la tabla oculta.
  if (window.tablaVisible && !window.tablaVisible()) tablaPendiente = true;
  else pintarTabla();
  if (window.consolaPistas) window.consolaPistas();
}
let tablaPendiente = false;
window.pintarTablaSiFalta = () => { if (tablaPendiente) pintarTabla(); };
// Álbumes de varios discos (en toda la biblioteca, no solo en lo filtrado), para el rótulo «Disco N».
let discosDe = null, discos = new Map();
function pintarTabla() {
  tablaPendiente = false;
  if (discosDe !== pistas) {
    discosDe = pistas;
    discos = new Map();
    for (const p of pistas) {
      const c = `${p.artista_album}\u0000${p.album}`;
      if (!discos.has(c)) discos.set(c, new Set());
      discos.get(c).add(p.disco || 1);
    }
  }
  const filas = [];
  let album = null, disco = null;
  visibles.forEach((p, i) => {
    // En la biblioteca, una cabecera con carátula por álbum; en una lista,
    // las pistas en su orden, sin agrupar.
    const clave = `${p.artista_album}\u0000${p.album}`;
    if (!listaActual && clave !== album) {
      album = clave;
      filas.push(
        `<tr class="album"><td colspan="6"><img class="mini-portada" data-id="${p.id}" data-clave="${esc(clave)}" alt="">` +
          `${esc(p.album)} — ${esc(p.artista_album)}</td></tr>`
      );
      disco = null;
    }
    if (!listaActual && discos.get(clave).size > 1 && (p.disco || 1) !== disco) {
      disco = p.disco || 1;
      filas.push(`<tr class="disco"><td colspan="6"><span>Disco ${disco}</span></td></tr>`);
    }
    filas.push(
      `<tr class="pista" data-i="${i}" data-id="${p.id}"${p.entrada != null ? ` data-entrada="${p.entrada}"` : ""}>` +
        `<td class="n">${listaActual ? i + 1 : p.numero ?? ""}</td><td>${esc(p.titulo)}</td><td>${esc(p.artista)}</td>` +
        `<td>${esc(p.album)}</td><td class="fmt">${marcaFormato(p)}</td><td class="dur">${tiempo(p.duracion)}</td></tr>`
    );
  });
  $("pistas").innerHTML = filas.join("");
  marcarSonando();
  if (window.cargarMiniPortadas) window.cargarMiniPortadas();
}

function marcarSonando() {
  // por la ruta que suena (la cola puede haberse barajado a medias)
  const p = estado && estado.ruta && estado.reproduccion !== "detenido" ? pistaPorRuta(estado.ruta) : null;
  for (const tr of $("pistas").querySelectorAll("tr.sonando")) if (!p || Number(tr.dataset.id) !== p.id) tr.classList.remove("sonando");
  if (p) for (const tr of $("pistas").querySelectorAll(`tr.pista[data-id="${p.id}"]`)) tr.classList.add("sonando");
}

$("pistas").addEventListener("click", (e) => {
  const tr = e.target.closest("tr.pista");
  if (!tr) return;
  // Ctrl+clic elige varias (para añadirlas juntas a una lista).
  if (e.ctrlKey || e.metaKey) {
    tr.classList.toggle("elegida");
    return;
  }
  for (const x of $("pistas").querySelectorAll("tr.elegida")) x.classList.remove("elegida");
  tr.classList.add("elegida");
  preanalizar(Number(tr.dataset.i));
});

// La pista elegida (y la de detrás) se mide ya, por si se pone: así empieza
// sin esperar al análisis del preamp automático. El primer clic de un doble
// clic también cuenta.
function preanalizar(i) {
  const ids = visibles.slice(i, i + 2).map((p) => p.id);
  if (ids.length) invoke("preanalizar", { ids }).catch(() => {});
}

$("pistas").addEventListener("dblclick", (e) => {
  const tr = e.target.closest("tr.pista");
  if (tr) reproducirDesde(Number(tr.dataset.i));
});

async function reproducirDesde(i, inicio = false) {
  let ids = visibles.map((p) => p.id), indice = i;
  // con el aleatorio encendido la cola sale barajada (aleatorio.js)
  if (window.colaAleatoria) ({ ids, indice } = window.colaAleatoria(ids, i, inicio));
  cola = ids;
  await invoke("reproducir", { ids: cola, indice });
}

$("buscar").addEventListener("input", dibujarTabla);

async function escanear() {
  const b = $("btn-escanear");
  b.disabled = true;
  avisar("Escaneando la biblioteca…");
  try {
    const r = await invoke("escanear");
    avisar(`Escaneo terminado: ${r.nuevas} nuevas, ${r.actualizadas} actualizadas, ${r.eliminadas} eliminadas` +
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

// ---------- Carpetas ----------

async function dibujarCarpetas() {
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

async function cargarDispositivos() {
  const lista = await invoke("listar_dispositivos");
  // En modo sistema el motor usa la salida en compartido: se muestra la elegida.
  const actual = (await invoke("dispositivo_elegido").catch(() => null)) || (await invoke("estado")).dispositivo;
  const sel = $("dispositivo");
  sel.innerHTML = lista
    .map((d) => `<option value="${esc(d.id)}" data-api="${esc(d.api)}" data-excl="${d.exclusivo ? 1 : 0}">${esc(d.nombre)}</option>`)
    .join("");
  if (actual && !lista.some((d) => d.id === actual)) {
    sel.insertAdjacentHTML("afterbegin", `<option value="${esc(actual)}">${esc(actual)} (no disponible)</option>`);
  }
  sel.value = actual;
}

$("dispositivo").addEventListener("change", async (e) => {
  await invoke("elegir_dispositivo", { id: e.target.value });
  cargarVolumen();
  setTimeout(pintarAtenuador, 300);
});

// ---------- Transporte ----------

$("btn-play").addEventListener("click", async () => {
  if (!estado || estado.reproduccion === "detenido") {
    // En la pantalla de reproducción suena el álbum que se ve (consola.js).
    if (window.consolaReproducir && (await window.consolaReproducir())) return;
    const elegida = $("pistas").querySelector("tr.elegida");
    if (visibles.length) await reproducirDesde(elegida ? Number(elegida.dataset.i) : 0, !elegida);
  } else if (estado.reproduccion === "pausado") {
    await invoke("continuar");
  } else {
    await invoke("pausar");
  }
});
$("btn-siguiente").addEventListener("click", () => invoke("siguiente"));
$("btn-anterior").addEventListener("click", () => invoke("anterior"));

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
  if (estado && estado.duracion) pintarReloj((barra.value / 1000) * estado.duracion, estado.duracion);
});
barra.addEventListener("change", async () => {
  if (estado && estado.duracion) await invoke("buscar", { segundos: (barra.value / 1000) * estado.duracion });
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

// ---------- Estado ----------

// Pista de una ruta (cada sondeo): un índice que se rehace cuando cambia la biblioteca, en vez de recorrerla entera.
let porRuta = new Map(), porRutaDe = null;
function pistaPorRuta(ruta) {
  if (porRutaDe !== pistas) {
    porRutaDe = pistas;
    porRuta = new Map(pistas.map((p) => [p.ruta, p]));
  }
  return porRuta.get(ruta);
}

// #portada solo hace falta para lo que llega por UPnP (upnp.js la rellena): la carátula de lo local la saca la consola
// de la caché del álbum. (Antes se pedía al motor la de cada pista al cambiar de pista, en pleno arranque de la pista.)
function soltarPortada() {
  if (portadaDe === null) return;
  portadaDe = null;
  $("portada").removeAttribute("src");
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
}

async function cargarSalida() {
  const o = await invoke("salida_obtener");
  opcionesSalida = o;
  $("resolucion-dac").value = o.resolucion_dac == null ? "" : String(o.resolucion_dac);
  $("conformado").checked = !!o.conformado;
  $("frecuencia-fija").value = o.frecuencia_fija == null ? "" : String(o.frecuencia_fija);
  $("fase-remuestreo").value = o.fase_remuestreo || "minima";
  mostrarFase();
}

async function guardarSalida() {
  const v = $("resolucion-dac").value;
  const f = $("frecuencia-fija").value;
  mostrarFase();
  try {
    // Lo más reciente (el sobremuestreo se cambia desde el EQ).
    opcionesSalida = await invoke("salida_obtener").catch(() => opcionesSalida);
    opcionesSalida = await invoke("salida_definir", {
      opciones: {
        ...opcionesSalida,
        resolucion_dac: v ? Number(v) : null,
        conformado: $("conformado").checked,
        frecuencia_fija: f ? Number(f) : null,
        fase_remuestreo: $("fase-remuestreo").value,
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
$("frecuencia-fija").addEventListener("change", guardarSalida);
$("fase-remuestreo").addEventListener("change", guardarSalida);

// Cada 250 ms; con la ventana oculta o minimizada, cada segundo (solo hace falta para el título y la bandeja).
let sondeoT = 0, sondeando = false;
async function sondear() {
  clearTimeout(sondeoT);
  if (sondeando) return;
  sondeando = true;
  try {
    const e = await invoke("estado");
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
    // Pista que llega por el renderer UPnP (upnp.js): título y portada de
    // sus metadatos.
    const u = window.upnpPista ? window.upnpPista(e) : null;
    $("titulo").textContent = u ? u.titulo : activo && p ? p.titulo : activo && e.ruta ? e.ruta.split(/[\\/]/).pop() : "Nada en reproducción";
    $("artista").textContent = u ? u.artista : activo && p ? `${p.artista} — ${p.album}` : "";
    if (u) {
      portadaDe = "upnp";
      window.upnpPortada($("portada"));
    } else {
      if (portadaDe === "upnp" && window.upnpOlvidarPortada) window.upnpOlvidarPortada();
      soltarPortada();
    }
    const dur = e.duracion || (p && p.duracion) || 0;
    if (!arrastrando) {
      pintarReloj(activo ? e.posicion : 0, activo ? dur : 0);
      barra.value = activo && dur ? Math.min(1000, (e.posicion / dur) * 1000) : 0;
    }
    $("dur").textContent = tiempo(activo ? dur : 0);
    const tit = $("titulo").textContent, art = u ? u.artista : activo && p ? p.artista : "";
    ponerTituloVentana(activo || u ? (art ? `${tit} — ${art}` : tit) : "");
    dibujarSenal(activo ? e.ruta_senal : null);
    $("verificada").hidden = !e.verificacion_anterior;
    $("verificada").textContent = e.verificacion_anterior ? `Pista anterior: ${e.verificacion_anterior}` : "";
    const textoError = e.dac === "reconectado" ? "El DAC volvió. Pulsa F5 para seguir donde se quedó." : e.error || "";
    $("error").hidden = !textoError;
    $("error").textContent = textoError;
    if (cambioPista) marcarSonando();
    if (window.peqAlSondear) window.peqAlSondear(e);
    if (window.consolaAlSondear) window.consolaAlSondear(e, p);
  } catch (err) {
    console.error(err);
  }
  sondeando = false;
  sondeoT = setTimeout(sondear, window.ventanaVisible() ? 250 : 1000);
}

// ---------- Arranque ----------

(async function iniciar() {
  try {
    await Promise.all([cargarPistas(), cargarDispositivos(), cargarSalida()]);
  } catch (e) {
    avisar(String(e));
  }
  sondear();
})();

// ---------- Volumen por hardware del DAC (§4e) ----------

// El volumen se cambia en el propio DAC (IAudioEndpointVolume en Windows,
// mezclador ALSA en Linux): las muestras no se tocan y la reproducción sigue
// siendo bit-perfect. Si el DAC no tiene volumen por hardware se dice y no se
// ofrece nada: no hay volumen digital. Al arrancar no se cambia: se lee.

const UMBRAL_SUBIDA_DAC_DB = 6;
let volumen = null;        // último estado leído del aparato
let volUltimo = null;      // último nivel pedido (o leído)
let volOcupado = false;    // hay un cambio en curso
let volPendiente = null;   // cambio pedido mientras había otro en curso
let volArrastrando = false;
let volPreguntando = false;

// Nota bajo los volúmenes del menú de Salida: breve, según la salida (exclusiva o compartida) y el DAC.
function pintarAvisoVolumen() {
  const compartida = !!(estado && estado.salida_compartida);
  const hw = !!(volumen && volumen.hardware);
  const t = compartida
    ? "Compartido: el volumen baja la señal antes del mezclador de Windows."
    : hw
      ? "Exclusivo: el volumen va en el DAC, por hardware (bit-perfect)."
      : "Modo Exclusivo activado: El volumen es controlado por el amplificador";
  if ($("aviso-volumen").textContent !== t) $("aviso-volumen").textContent = t;
}

function textoNivel(v, n) {
  if (!v.en_db) return `${Math.round(n)} / ${Math.round(v.maximo)}`;
  const signo = n <= -0.05 ? "−" : n >= 0.05 ? "+" : "";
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
  const p = max > min ? Math.min(100, Math.max(0, ((Number(entrada.value) - min) / (max - min)) * 100)) : 0;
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
    const lo = v.en_db ? Math.min(v.nivel, Math.max(v.minimo, v.maximo - 80)) : v.minimo;
    des.min = String(lo);
    des.max = String(v.maximo);
    des.step = v.en_db ? String(v.paso >= 0.25 ? v.paso : 0.25) : "1";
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
  if (volumen.en_db && n - desde >= UMBRAL_SUBIDA_DAC_DB) {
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
  if (n - desde >= UMBRAL_SUBIDA_DAC_DB) {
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
  atenT = setTimeout(() => { atenUltimo = null; }, 1500);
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
  const n = Math.min(0, Math.max(-60, base + (e.deltaY < 0 ? 1 : -1)));
  $("aten-nivel").value = String(n);
  rellenoVol($("aten-nivel"));
  atenuadorPedido(n);
}, { passive: false });

// Se vuelve a leer cada segundo: el volumen también cambia desde Windows,
// desde el propio DAC o desde otro programa.
// (Oculta o minimizada, cada 5 s: el motor ya vigila el volumen por su cuenta.)
let volumenT = 0;
function sondearVolumen() {
  clearTimeout(volumenT);
  cargarVolumen().finally(() => { pintarAtenuador(); clearTimeout(volumenT); volumenT = setTimeout(sondearVolumen, window.ventanaVisible() ? 1000 : 5000); });
}
sondearVolumen();
// Al volver a verse la ventana, todo al día enseguida.
window.addEventListener("ventana-visible", () => { sondear(); sondearVolumen(); });
