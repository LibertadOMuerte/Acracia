"use strict";
// Los dos recorridos punto a punto de la etiqueta del disco (consola.js, pintarDiscoAhora): el fondo en trama (paso 1)
// y el papel deslavado (paso 3). Están aparte para hacerlos en su propio hilo (disco-hilo.js) sin parar la interfaz; si
// el hilo no se puede crear, consola.js los llama aquí mismo. Funciones sueltas con todo por parámetro: dentro de
// pintarDiscoAhora el navegador no las compilaba bien y con portada tardaban 5 veces más.
(function (raiz) {
  const CANALES_RGB = 3, CANALES_RGBA = 4, CANAL_MAX = 255; // píxeles de un lienzo: RGBA de 8 bits

  // Paso 1: el fondo de la etiqueta en `d` (los puntos de fuera no se tocan). `L`: la luminosidad de la portada o
  // null. `E`: las constantes de la etiqueta (ETIQUETA, en consola.js).
  function fondoEtiqueta(d, geo, M, L, papel, tinta, aro, E) {
    const { n, punto, borde, dist, vari, alfa, enAro, luz, celda } = geo;
    for (let j = 0; j < n; j++) {
      const i = punto[j];
      // con portada, la portada impresa: lo oscuro en tinta; un poco del ruido del papel para que no quede perfecta
      const mancha = L
        ? Math.min(1, Math.max(0, (E.PORTADA_UMBRAL - L[luz[j]]) * E.PORTADA_CONTRASTE + (M[i] - 0.5) * E.PORTADA_RUIDO))
        : Math.min(1, Math.max(0, (M[i] - 0.5) / E.MANCHA_CORTE));
      const cob = Math.max(borde[j], mancha), rad = Math.sqrt(cob) * celda * E.PUNTO_RADIO;
      let k = Math.min(1, Math.max(0, rad - dist[j] + 0.5));
      if (cob > E.COBERTURA_LLENA) k = 1;
      if (cob < E.COBERTURA_VACIA) k = 0;
      const base = enAro[j] ? aro : tinta, o = i * CANALES_RGBA, va = vari[j];
      for (let ch = 0; ch < CANALES_RGB; ch++) d[o + ch] = papel[ch] * va * (1 - k) + base[ch] * k;
      d[o + CANALES_RGB] = alfa[j];
    }
  }

  // Paso 3: el papel deslavado sobre lo ya pintado (`e`, RGBA del lienzo entero). `D`: ETIQUETA.DESLAVADO.
  function deslavar(e, W, G, destenido, D) {
    const puntos = e.length / CANALES_RGBA;
    for (let i = 0, o = 0; i < puntos; i++, o += CANALES_RGBA) {
      if (!e[o + CANALES_RGB]) continue;
      const lum = (e[o] + e[o + 1] + e[o + 2]) / (CANALES_RGB * CANAL_MAX), gris = lum * CANAL_MAX;
      const w = (D.base + Math.max(0, W[i] - D.umbral)) * (D.min + D.rango * Math.min(1, lum * D.luz)), gr = G[i] * D.grano;
      for (let ch = 0; ch < CANALES_RGB; ch++) {
        const v = e[o + ch] + (gris - e[o + ch]) * D.gris;
        e[o + ch] = v + (destenido[ch] - v) * w + gr;
      }
    }
  }

  raiz.discoPuntos = Object.freeze({ fondoEtiqueta, deslavar });
})(self);
