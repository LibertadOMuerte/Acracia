// Identificación, calidad y búsqueda de formatos. La biblioteca reemplaza
// el array de pistas al recargar. Los índices solo valen para ese array.
"use strict";

const MAX_PALABRAS_FORMATO = 128;
// Formato del archivo
const BITS_ALTA_RESOLUCION = 24;          // desde 24 bits es alta resolución…
const FRECUENCIA_MAXIMA_CD_HZ = 48000;    // …y también por encima de 48 kHz
const FRECUENCIA_BASE_44K1_HZ = 44100;    // las dos familias de frecuencias (DSD64 = 64 × 44,1 kHz)
const FRECUENCIA_BASE_48K_HZ = 48000;
const MULTIPLOS_DSD = [64, 128, 256, 512]; // DSD64…DSD512

// Formato de un archivo como en la pantalla: «FLAC 16/44.1», «ALAC 24/96»,
// «MP3». Un M4A con bits es ALAC (sin pérdida); sin ellos, AAC.
const CON_PERDIDA = new Set(["MP3", "OGG", "OPUS", "MPC", "WMA", "AAC", "MP2"]);
function nombreFormato(p) {
  const f = String(p.formato || "").toUpperCase();
  if (f === "M4A" || f === "MP4") return p.bits ? "ALAC" : "AAC";
  return f || "?";
}
// DSD64, DSD128…: cuántas veces la frecuencia base de su familia (44,1 o 48 kHz).
function multiploDsd(f) {
  return Math.round(f / (f % FRECUENCIA_BASE_44K1_HZ === 0 ? FRECUENCIA_BASE_44K1_HZ : FRECUENCIA_BASE_48K_HZ));
}
function formato(p) {
  const f = nombreFormato(p);
  if (CON_PERDIDA.has(f) || !p.bits || !p.frecuencia) return f;
  // DSD: 1 bit a 2,8 MHz o más; se nombra como DSD64, DSD128…
  if (p.bits === 1) return `${f} DSD${multiploDsd(p.frecuencia)}`;
  return `${f} ${p.bits}/${+(p.frecuencia / HZ_POR_KHZ).toFixed(1)}`;
}
// Calidad del archivo en tres segmentos: 3 alta resolución, 2 CD, 1 con pérdida.
function calidadArchivo(p) {
  if (!p) return "q-cd";
  if (CON_PERDIDA.has(nombreFormato(p))) return "q-lossy";
  return (p.bits || 0) >= BITS_ALTA_RESOLUCION || (p.frecuencia || 0) > FRECUENCIA_MAXIMA_CD_HZ ? "q-hi" : "q-cd";
}

function textoDe(p) {
  if (p._texto == null) p._texto = normalizar(`${p.titulo} ${p.artista} ${p.album} ${p.artista_album}`);
  return p._texto;
}
function coincide(p, palabras) {
  const l = lecturaBusqueda(palabras);
  return coincideConFormatos(p, palabras, l);
}
function coincideConFormatos(p, palabras, filtros) {
  return palabras.every((w, i) => filtros[i] ? filtros[i](p) : textoDe(p).includes(w));
}

// ---------- ¿La búsqueda nombra un disco o una canción? (rejilla de álbumes, consola.js) ----------
// Un disco sale en la rejilla si su nombre y su artista bastan para la búsqueda («kind of blue», «miles»). Una pista
// sale aparte, como canción, si para encontrarla hace falta algo suyo que no dice el disco, su título o un artista
// invitado («lazarus», «radiohead creep», «julian casablancas»), o si su título lleva todo lo buscado («blackstar», que
// también es el disco). «Miles Davis» no saca «Milestones»: el disco ya lo dice todo. Las palabras que son un formato
// (lecturaBusqueda) filtran igual en los dos casos.
function textoDiscoDe(p) {
  if (p._textoDisco == null) p._textoDisco = normalizar(`${p.album} ${p.artista_album || p.artista}`);
  return p._textoDisco;
}
function textoTituloDe(p) {
  if (p._textoTitulo == null) p._textoTitulo = normalizar(p.titulo);
  return p._textoTitulo;
}
function discoNombrado(p, palabras, filtros) {
  return palabras.every((w, i) => filtros[i] ? filtros[i](p) : textoDiscoDe(p).includes(w));
}
function cancionNombrada(p, palabras, filtros) {
  let deTexto = 0, enTitulo = 0, fueraDelDisco = false;
  for (let i = 0; i < palabras.length; i++) {
    if (filtros[i]) {
      if (!filtros[i](p)) return false;
      continue;
    }
    const w = palabras[i];
    if (!textoDe(p).includes(w)) return false;
    deTexto++;
    if (textoTituloDe(p).includes(w)) enTitulo++;
    if (!textoDiscoDe(p).includes(w)) fueraDelDisco = true;
  }
  return deTexto > 0 && (enTitulo === deTexto || fueraDelDisco);
}

// ---------- Lo más parecido primero ----------
// Cuánto se parece un nombre (título, álbum o artista) a lo buscado, con las palabras de texto que aparecen en él:
// primero los que las tienen todas; dentro de eso, igual del todo, igual sin lo que va entre paréntesis («Welcome to
// Chaos» antes que «Welcome to Chaos (Instrumental)»), empieza igual, todas al principio de una palabra, y el resto.
const PARECIDO = Object.freeze({ igual: 4, igualSinParentesis: 3, empieza: 2, palabrasEnteras: 1, dentro: 0, nada: -1 });
const PARECIDO_TODAS = 10;   // tener todas las palabras pesa más que cualquier nivel
function parecido(nombre, palabras) {
  const n = normalizar(nombre), suyas = palabras.filter((w) => n.includes(w));
  if (!suyas.length) return PARECIDO.nada;
  const extra = suyas.length === palabras.length ? PARECIDO_TODAS : 0;
  const llano = textoLlano(nombre), q = textoLlano(suyas.join(" "));
  if (!q) return extra + PARECIDO.dentro;
  if (llano === q) return extra + PARECIDO.igual;
  if (tituloBase(nombre) === q) return extra + PARECIDO.igualSinParentesis;
  if (llano.startsWith(q)) return extra + PARECIDO.empieza;
  const conEspacios = ` ${llano} `;
  if (q.split(" ").every((w) => conEspacios.includes(` ${w}`))) return extra + PARECIDO.palabrasEnteras;
  return extra + PARECIDO.dentro;
}
// `lista` ordenada de más a menos parecida (`nota(x)` da el parecido); a igual parecido, el orden que traía.
function porParecido(lista, nota) {
  const notas = new Map(lista.map((x) => [x, nota(x)]));
  return [...lista].sort((a, b) => notas.get(b) - notas.get(a));
}

// ---------- Formatos: escribirlos en la búsqueda («flac», «dsd»…) y la tecla Formato de la LCD (barra-sup.js) ----------
// Familia de cada archivo: las variantes de un mismo formato van juntas (WAVE, RF64 y BWF son WAV; AIF y AIFC, AIFF;
// OGA, OGG). Un ISO de SACD se guarda como «SACD».
const FAMILIA_FORMATO = { WAVE: "WAV", RF64: "WAV", BWF: "WAV", AIF: "AIFF", AIFC: "AIFF", OGA: "OGG" };
const FAMILIAS_DSD = ["DSF", "DFF", "SACD"];
function familiaFormato(p) {
  const f = nombreFormato(p);
  return Object.hasOwn(FAMILIA_FORMATO, f) ? FAMILIA_FORMATO[f] : f;
}
const esDsd = (p) => p.bits === 1 || FAMILIAS_DSD.includes(familiaFormato(p));
const tasaDsd = (n) => (p) => {
  return esDsd(p) && multiploDsd(p.frecuencia || 0) === n;
};
const deFamilia = (...fs) => (p) => fs.includes(familiaFormato(p));
// Palabras que no son el nombre de una familia: «dsd» y «sacd» reúnen todo el DSD (DSF, DFF e ISO de SACD);
// «dsd64»…«dsd512», solo esa tasa.
const ALIAS_FORMATO = {
  dsd: esDsd, sacd: esDsd, iso: deFamilia("SACD"),
  ...Object.fromEntries(MULTIPLOS_DSD.map((n) => [`dsd${n}`, tasaDsd(n)])),
  m4a: deFamilia("ALAC", "AAC"), vorbis: deFamilia("OGG"), aif: deFamilia("AIFF"), wave: deFamilia("WAV"), wavpack: deFamilia("WV"),
};
// Una palabra de la búsqueda que nombra un formato filtra por formato, no por texto, si la biblioteca tiene algún
// archivo de ese formato (si no, es texto). Se decide una vez por palabra y biblioteca, no en cada pista.
let formatosDe = null;
const formatoPalabra = new Map();
const calidades = new Map();
const familias = new Set();

function invalidarBusqueda() {
  formatosDe = lecturaDe = lecturaPal = null;
  formatoPalabra.clear();
  calidades.clear();
  familias.clear();
}

// Un recorrido por biblioteca. Teclear una palabra que no es un formato
// ya no necesita probarla contra todas las pistas antes de filtrar.
function indexarFormatos() {
  if (formatosDe === pistas) return;
  invalidarBusqueda();
  formatosDe = pistas;
  for (const pista of pistas) familias.add(familiaFormato(pista));
}
function formatoBuscado(w) {
  indexarFormatos();
  if (formatoPalabra.has(w)) return formatoPalabra.get(w);
  let f = null;
  if (Object.hasOwn(ALIAS_FORMATO, w)) {
    const alias = ALIAS_FORMATO[w];
    if (pistas.some(alias)) f = alias;
  } else if (/^[a-z0-9]{2,5}$/.test(w) && familias.has(w.toUpperCase())) {
    f = deFamilia(w.toUpperCase());
  }
  if (formatoPalabra.size >= MAX_PALABRAS_FORMATO) formatoPalabra.delete(formatoPalabra.keys().next().value);
  formatoPalabra.set(w, f);
  return f;
}
// Cómo se lee la búsqueda entera: por cada palabra, la prueba de su formato o null (texto). Si leída con formatos no
// encuentra nada en toda la biblioteca, se lee toda como texto: «opus» da los archivos Opus, pero «opus 131» o «opus
// live» encuentran la obra o el grupo. Una vez por búsqueda (las llamadas de una misma pasada traen el mismo array).
let lecturaDe = null, lecturaPal = null, lecturaQ = "", lectura = [];
function lecturaBusqueda(palabras) {
  if (lecturaDe === pistas && lecturaPal === palabras) return lectura;
  const q = palabras.join(" ");
  if (lecturaDe !== pistas || lecturaQ !== q) {
    const fs = palabras.map(formatoBuscado);
    const hay = fs.some(Boolean) && pistas.some(p => coincideConFormatos(p, palabras, fs));
    lectura = hay ? fs : palabras.map(() => null);
    lecturaDe = pistas;
    lecturaQ = q;
  }
  lecturaPal = palabras;
  return lectura;
}
// El formato que nombra una palabra de la búsqueda, como sale en su sello («flac» → «FLAC», «dsd64» → «DSD64»; «sacd»,
// que reúne todo el DSD, → «DSD»), si la biblioteca tiene alguno; si no, null.
function nombreFormatoBuscado(w) {
  const k = normalizar(w), f = formatoBuscado(k);
  if (!f) return null;
  return f === esDsd ? "DSD" : k.toUpperCase();
}
// La prueba de un formato elegido (tecla Formato o sello de la búsqueda): una familia de la biblioteca («FLAC»,
// «SACD») o, si no lo es, una de las palabras de ALIAS_FORMATO («DSD», «DSD64», «M4A»…).
function pruebaFormato(nombre) {
  const k = String(nombre).toLowerCase();
  indexarFormatos();
  const esFamilia = familias.has(nombre);
  return !esFamilia && Object.hasOwn(ALIAS_FORMATO, k) ? ALIAS_FORMATO[k] : deFamilia(nombre);
}
// El color del sello de un formato, como el de los discos: amarillo si todo es de alta resolución (y DSD), gris si todo
// es con pérdida y crema en los demás casos.
function calidadFormato(nombre) {
  const acepta = pruebaFormato(nombre);
  if (calidades.has(nombre)) return calidades.get(nombre);
  let calidad;
  for (const p of pistas) {
    if (!acepta(p)) continue;
    const actual = calidadArchivo(p);
    if (calidad && calidad !== actual) { calidad = "q-cd"; break; }
    calidad = actual;
  }
  if (calidad) calidades.set(nombre, calidad);
  return calidad || "q-cd";
}
// Las familias que hay en la biblioteca, en el orden de la tecla Formato: DSD, sin pérdida y con pérdida; dentro de
// cada grupo, por nombre.
function formatosBiblioteca() {
  indexarFormatos();
  const grupo = (f) => (FAMILIAS_DSD.includes(f) ? 0 : CON_PERDIDA.has(f) ? 2 : 1);
  return [...familias].filter(f => f !== "?").sort((a, b) => grupo(a) - grupo(b) || a.localeCompare(b));
}
