// Opciones › Sistema › Caché: cuánto disco puede usar Acracia (portadas y picos del preamp). Y el aviso cuando los
// datos de preamp de una biblioteca enorme no caben en su parte. Rust: cache.rs y comandos/cache.rs.
"use strict";

(() => {
  // Lo que se puede elegir (MB); el deslizador recorre la lista.
  const TAMANOS_MB = Object.freeze([64, 128, 256, 512, 1024, 2048, 4096, 8192]);
  const MB_POR_GB = 1024;
  const BYTES_POR_MB = 1024 * 1024;

  const barra = $("cache-tam"), usado = $("cache-usado");
  barra.max = TAMANOS_MB.length - 1;

  const nombre = (mb) => (mb >= MB_POR_GB ? `${mb / MB_POR_GB} GB` : `${mb} MB`);
  // Lo que ocupa algo: con un decimal si es poco.
  function ocupa(bytes) {
    const mb = bytes / BYTES_POR_MB, gb = mb >= MB_POR_GB, n = gb ? mb / MB_POR_GB : mb;
    return `${n.toLocaleString("es", { maximumFractionDigits: gb || n < 10 ? 1 : 0 })} ${gb ? "GB" : "MB"}`;
  }

  function pintar() {
    const texto = nombre(TAMANOS_MB[barra.value]);
    $("cache-tam-v").textContent = texto;
    barra.setAttribute("aria-valuetext", texto);
  }

  async function leer() {
    try {
      const c = await invoke("cache_obtener");
      const i = TAMANOS_MB.findIndex((mb) => mb >= c.mib);
      barra.value = i < 0 ? TAMANOS_MB.length - 1 : i;
      usado.textContent = `Ahora ocupa ${ocupa(c.usado)}.`;
      pintar();
    } catch (e) {
      avisar(String(e));
    }
  }

  barra.addEventListener("input", pintar);
  barra.addEventListener("change", async () => {
    try {
      await invoke("cache_definir", { mib: TAMANOS_MB[barra.value] });
      preguntado = false;
    } catch (e) {
      avisar(String(e));
      leer();
    }
  });
  $("btn-opciones").addEventListener("click", leer);

  // ---------- la biblioteca no cabe ----------

  const dialogo = $("dialogo-cache");
  let preguntado = false; // con Esc no se guarda nada: se vuelve a preguntar la próxima vez que se abra Acracia

  function responder(entero) {
    dialogo.close();
    invoke("cache_preamp_entero", { entero }).catch((e) => avisar(String(e)));
  }
  $("cache-poco").addEventListener("click", () => responder(false));
  $("cache-todo").addEventListener("click", () => responder(true));

  // Con cada lectura del motor (app.js). Espera a que no haya otra ventana abierta ni esté la de Acracia oculta.
  window.avisarCachePreamp = (noCabe) => {
    if (!noCabe) {
      preguntado = false;
      if (dialogo.open) dialogo.close();
      return;
    }
    if (preguntado || document.querySelector("dialog[open]") || !window.ventanaVisible()) return;
    preguntado = true;
    $("cache-que").textContent = `Biblioteca enorme: el preamp de sus ${noCabe.albumes.toLocaleString("es")} álbumes ocuparía ${ocupa(noCabe.bytes)}.`;
    $("cache-nota").textContent = `Tiene reservados ${ocupa(noCabe.limite)}. Poco a poco: solo los álbumes que más escuches.`;
    dialogo.showModal();
    $("cache-poco").focus();
  };
})();
