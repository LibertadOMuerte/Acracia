// Menú del icono de la bandeja: encender/apagar el ecualizador y pasar de
// modo EXCLUSIVO a SISTEMA sin abrir la ventana. Rust solo avisa (evento
// «bandeja»); el cambio se hace aquí por el mismo camino que los botones,
// con sus avisos de volumen. Si hace falta confirmar algo, se muestra la
// ventana. Después se informa del estado para las casillas del menú.
"use strict";

(function () {
  const RETARDO_MENU_MS = 50;

  const T = window.__TAURI__;
  if (!T || !T.event) return;

  let ultimo = "";
  let pendiente = 0;
  window.bandejaInformar = () => {
    if (pendiente) return;
    pendiente = setTimeout(() => {
      pendiente = 0;
      const eq = window.peqActivado ? window.peqActivado() : null;
      const modo = window.sistemaModo ? window.sistemaModo() : null;
      if (eq === null || modo === null) return;
      const clave = `${eq}|${modo}`;
      if (clave === ultimo) return;
      ultimo = clave;
      invoke("bandeja_estado", { eq: !!eq, sistema: modo === "sistema" }).catch(() => (ultimo = ""));
    }, RETARDO_MENU_MS);
  };

  // Mientras se atiende una orden de la bandeja, cualquier aviso que se abra
  // trae la ventana (puede estar oculta en la bandeja o minimizada).
  let atendiendo = 0;
  const abrirModal = HTMLDialogElement.prototype.showModal;
  HTMLDialogElement.prototype.showModal = function () {
    if (atendiendo) invoke("bandeja_mostrar").catch(() => {});
    return abrirModal.call(this);
  };

  T.event.listen("bandeja", async (e) => {
    atendiendo++;
    try {
      if (e.payload === "eq" && window.peqPonerActivado) {
        await window.peqPonerActivado(!window.peqActivado());
      } else if ((e.payload === "exclusivo" || e.payload === "sistema") && window.sistemaCambiar) {
        await window.sistemaCambiar(e.payload);
      }
    } catch (err) {
      console.error(err);
    }
    atendiendo--;
    // Haya cambiado o no (p. ej. se canceló el aviso), las casillas vuelven a la verdad.
    ultimo = "";
    window.bandejaInformar();
  });

  window.bandejaInformar();
})();
