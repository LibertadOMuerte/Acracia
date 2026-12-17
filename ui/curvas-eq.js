// Curvas del motor compartidas por el editor de EQ y la ruta de señal.
"use strict";

const curvasEq = (() => {
  const NOMBRE_TIPO = Object.freeze({ PK: "Campana", LSQ: "Graves", HSQ: "Agudos" });
  const F_MIN_HZ = 20, F_MAX_HZ = 20_000;
  const TOLERANCIA_RELATIVA = 0.001; // ±0,1 % en los extremos de una medición o del zoom
  const enRango = (f, min, max) => f >= min * (1 - TOLERANCIA_RELATIVA) && f <= max * (1 + TOLERANCIA_RELATIVA);

  // Índice inferior del intervalo que contiene f en una serie creciente.
  function tramo(frecuencias, f) {
    let lo = 0, hi = frecuencias.length - 1;
    while (hi - lo > 1) {
      const medio = (lo + hi) >> 1;
      if (frecuencias[medio] <= f) lo = medio;
      else hi = medio;
    }
    return lo;
  }

  function interpolar(f, desde, hasta, a, b) {
    if (f <= desde) return a;
    if (f >= hasta) return b;
    const t = Math.log(f / desde) / Math.log(hasta / desde);
    return a + (b - a) * t;
  }

  // La respuesta del filtro se prolonga con el valor del extremo más cercano.
  function valorEn(frecuencias, valores, f) {
    const n = frecuencias.length;
    if (!n) return 0;
    if (f <= frecuencias[0]) return valores[0] ?? 0;
    if (f >= frecuencias[n - 1]) return valores[n - 1] ?? 0;
    const lo = tramo(frecuencias, f), hi = lo + 1;
    return interpolar(f, frecuencias[lo], frecuencias[hi], valores[lo] ?? 0, valores[hi] ?? 0);
  }

  // La curva medida solo existe donde el auricular tiene datos.
  function valorConHuecos(frecuencias, valores, f) {
    const n = frecuencias.length;
    if (!n || !enRango(f, frecuencias[0], frecuencias[n - 1])) return null;
    const lo = tramo(frecuencias, f), hi = Math.min(lo + 1, n - 1);
    const a = valores[lo], b = valores[hi];
    if (a == null || b == null) return a ?? b ?? null;
    return interpolar(f, frecuencias[lo], frecuencias[hi], a, b);
  }

  return Object.freeze({ NOMBRE_TIPO, F_MIN_HZ, F_MAX_HZ, enRango, valorEn, valorConHuecos });
})();
