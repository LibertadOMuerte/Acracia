"use strict";
// Canal entre el lienzo de la consola y el hilo del disco. Cada paso entrega
// la propiedad del búfer al hilo. Si falla el canal, los pintados posteriores
// ejecutan los mismos cálculos localmente con un búfer nuevo.
function crearPintorDisco(etiqueta) {
  let hilo = null, vinId = 0, pedidos = 0;
  const esperan = new Map();
  try {
    hilo = new Worker("disco-hilo.js");
  } catch (e) {
    console.info("Disco sin hilo propio:", e.message);
  }
  function abandonar(motivo) {
    console.error("Hilo del disco", motivo);
    hilo?.terminate();
    hilo = null;
    for (const r of esperan.values()) r.mal(new Error(motivo));
    esperan.clear();
  }
  if (hilo) {
    hilo.onmessage = ({ data }) => {
      const r = esperan.get(data.id);
      if (!r) return;
      esperan.delete(data.id);
      if (data.error) r.mal(new Error(data.error));
      else r.bien(data.buffer);
    };
    hilo.onmessageerror = () => abandonar("No se pudo leer la respuesta");
    hilo.onerror = (e) => {
      e.preventDefault();
      abandonar(e.message || "error");
    };
  }
  function enviar(mensaje, transferir = []) {
    try {
      hilo.postMessage(mensaje, transferir);
    } catch (error) {
      // Un fallo síncrono también debe liberar todas las promesas pendientes.
      abandonar(error.message);
    }
  }
  function pedir(msg, img) {
    const id = ++pedidos, { width, height } = img;
    return new Promise((bien, mal) => {
      esperan.set(id, { bien, mal });
      enviar({ ...msg, id, vinilo: vinId, buffer: img.data.buffer }, [img.data.buffer]);
    }).then((buffer) => new ImageData(new Uint8ClampedArray(buffer), width, height));
  }
  return {
    activo: () => hilo !== null,
    // Lo que no cambia de un disco a otro, una vez por tamaño.
    vinilo(v) {
      vinId++;
      if (hilo) enviar({ tipo: "vinilo", id: vinId, geo: v.geo, M: v.M, W: v.W, G: v.G, E: etiqueta });
    },
    async fondo(v, img, L, papel, tinta, aro) {
      if (hilo) return pedir({ tipo: "fondo", L, papel, tinta, aro }, img);
      discoPuntos.fondoEtiqueta(img.data, v.geo, v.M, L, papel, tinta, aro, etiqueta);
      return img;
    },
    async deslavar(v, img, destenido) {
      if (hilo) return pedir({ tipo: "deslavar", destenido }, img);
      discoPuntos.deslavar(img.data, v.W, v.G, destenido, etiqueta.DESLAVADO);
      return img;
    },
  };
}
