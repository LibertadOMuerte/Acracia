// Arranque con Windows (oculto en la bandeja) y «al cerrar, seguir en la
// bandeja». El backend está en src-tauri/src/arranque.rs.
"use strict";

(function () {
  const $ = (id) => document.getElementById(id);
  const caja = $("ajustes-arranque");
  const sistema = $("arranque-sistema");
  const bandeja = $("arranque-bandeja");
  const nota = $("arranque-nota");
  if (!caja) return;

  const linux = /Linux/i.test(navigator.userAgent) && !/Windows/i.test(navigator.userAgent);
  if (linux) $("arranque-texto").textContent = "Iniciar con la sesión";

  function pintar(e) {
    if (!e || !e.disponible) {
      caja.hidden = true;
      return;
    }
    caja.hidden = false;
    sistema.checked = !!e.iniciar_con_sistema;
    bandeja.checked = !!e.cerrar_a_bandeja;
    let t = "";
    if (e.error) t = e.error;
    else if (e.desactivado_por_windows) t = "Deshabilitado en el Administrador de tareas (Inicio). Actívalo aquí para habilitarlo.";
    else if (e.iniciar_con_sistema && e.otra_ruta) t = `Arranca otra copia del programa: ${e.otra_ruta}. Apágalo y vuelve a encenderlo para usar esta.`;
    nota.textContent = t;
    nota.hidden = !t;
  }

  async function definir(args) {
    try {
      pintar(await invoke("arranque_definir", { iniciarConSistema: null, cerrarABandeja: null, ...args }));
    } catch (err) {
      if (window.avisar) window.avisar(String(err));
      cargar();
    }
  }

  async function cargar() {
    try {
      pintar(await invoke("arranque_estado"));
    } catch (err) {
      caja.hidden = true;
    }
  }

  sistema.addEventListener("change", () => definir({ iniciarConSistema: sistema.checked }));
  bandeja.addEventListener("change", () => definir({ cerrarABandeja: bandeja.checked }));
  // Al volver a la ventana (p. ej. desde la bandeja) por si se cambió en el
  // Administrador de tareas.
  window.addEventListener("focus", cargar);
  cargar();
})();
