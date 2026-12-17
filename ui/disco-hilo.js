"use strict";
// Hilo del disco: los recorridos punto a punto de su etiqueta (disco-puntos.js), fuera del hilo de la interfaz.
// consola.js le manda una vez por tamaño lo que no cambia de un disco a otro (geometría de la trama, ruidos y
// constantes) y luego, por cada paso, la imagen (que pasa de un hilo a otro sin copiarse) y los colores.
importScripts("disco-puntos.js");

let vinilo = null;
self.onmessage = ({ data: m }) => {
  if (m.tipo === "vinilo") {
    vinilo = m;
    return;
  }
  // un pedido para un tamaño anterior: consola.js ya no lo quiere
  if (!vinilo || m.vinilo !== vinilo.id) {
    self.postMessage({ id: m.id, error: "vinilo anterior" });
    return;
  }
  const d = new Uint8ClampedArray(m.buffer);
  if (m.tipo === "fondo") self.discoPuntos.fondoEtiqueta(d, vinilo.geo, vinilo.M, m.L, m.papel, m.tinta, m.aro, vinilo.E);
  else self.discoPuntos.deslavar(d, vinilo.W, vinilo.G, m.destenido, vinilo.E.DESLAVADO);
  self.postMessage({ id: m.id, buffer: d.buffer }, [d.buffer]);
};
