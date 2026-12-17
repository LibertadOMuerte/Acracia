// Reglas de coincidencia compartidas por la biblioteca y la revisión de etiquetas.
// Solo dependen de los textos y pistas recibidos.
"use strict";

// Búsqueda: todas las palabras deben aparecer, sin distinguir mayúsculas ni
// acentos («cafe» encuentra «Café»).
function normalizar(s) {
  return String(s ?? "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

function palabrasBusqueda(texto) {
  return normalizar(texto).split(/\s+/).filter(Boolean);
}

function textoLlano(texto) {
  return normalizar(texto).replace(/[^\p{L}\p{N}]+/gu, " ").trim();
}

function tituloBase(texto) {
  return textoLlano(String(texto || "").replace(/[([{][^)\]}]*[)\]}]/g, " "));
}

function mismoTitulo(a, b) {
  const titulo = textoLlano(a);
  if (!titulo) return false;
  if (titulo === textoLlano(b)) return true;
  const base = tituloBase(a);
  return !!base && base === tituloBase(b);
}

// Empareja las pistas de la biblioteca con las del disco: primero por título, luego por n.º (y disco), luego
// por duración (±2 s, una sola que encaje). Lo que queda, sin pareja.
function emparejarPistas(locales, remotas) {
  const TOLERANCIA_NUMERO_S = 10;
  const TOLERANCIA_DURACION_S = 2;
  const LETRAS_MINIMAS_INCLUSION = 4;

  const libres = new Set(remotas.map((_, k) => k));
  const out = locales.map((p) => ({ p, t: null, como: "" }));
  const tomar = (o, k, como) => { o.t = remotas[k]; o.como = como; libres.delete(k); };
  const pasada = (como, igual) => {
    for (const o of out) {
      if (o.t) continue;
      let candidata = null;
      for (const k of libres) {
        if (!igual(o.p, remotas[k])) continue;
        // Por duración solo se acepta una coincidencia inequívoca.
        if (candidata !== null) { candidata = null; break; }
        candidata = k;
        if (como !== "duración") break;
      }
      if (candidata !== null) tomar(o, candidata, como);
    }
  };
  pasada("título", (p, r) => mismoTitulo(p.titulo, r.titulo));
  pasada("título", (p, r) => {
    const a = tituloBase(p.titulo), b = tituloBase(r.titulo);
    return a.length >= LETRAS_MINIMAS_INCLUSION && b.length >= LETRAS_MINIMAS_INCLUSION &&
      (a.includes(b) || b.includes(a));
  });
  const cerca = (p, r, s) => !(p.duracion > 0 && r.duracion > 0) || Math.abs(p.duracion - r.duracion) <= s;
  pasada("n.º", (p, r) => p.numero != null && p.numero === r.numero && (p.disco || 1) === (r.disco || 1) && cerca(p, r, TOLERANCIA_NUMERO_S));
  pasada("duración", (p, r) => p.duracion > 0 && r.duracion > 0 && Math.abs(p.duracion - r.duracion) <= TOLERANCIA_DURACION_S);
  // Primero las parejas en orden de disco y pista. Las sueltas van al final.
  return out.sort((a, b) => {
    if (a.t && b.t) return (a.t.disco || 1) - (b.t.disco || 1) || a.t.numero - b.t.numero;
    if (a.t) return -1;
    if (b.t) return 1;
    return (a.p.numero || 0) - (b.p.numero || 0);
  });
}
