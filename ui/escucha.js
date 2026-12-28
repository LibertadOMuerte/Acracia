// Perfiles por salida: cada salida (DAC, monitor, altavoces…) vuelve a poner
// sola el perfil que tenía (src-tauri/src/escucha.rs).
// Se vinculan desde el menú Perfil, como en Poweramp
// (Preset › Assign): cada perfil guardado lleva sus salidas y la tecla
// «Vincular», que despliega las salidas con casillas. En la barra del EQ, a la
// derecha, la salida en uso en gris: solo un indicador. El interruptor está en
// Opciones › Ecualizador › Perfiles.
"use strict";

(() => {
  const CAMBIO_DISPOSITIVO_MS = 400;
  const FICHAS_MAX = 2;   // en la fila de un perfil, como mucho tantas salidas; las demás, en una ficha «+N»
  const PANEL_AIRE_PX = 6;      // el menú de las casillas, a tanto del menú Perfil…
  const PANEL_MARGEN_PX = 8;    // …y sin salirse del EQ (si no cabe a la derecha, se mete encima)
  const TEXTO = Object.freeze({
    sinVincular: "Sin vincular",
    tituloSub: "Ponerlo solo al usar",
    sinSalidas: "Elige una salida en Salida y aparecerá aquí.",
    enUso: "en uso",
    sinConectar: "sin conectar",
    vincular: "Vincular dispositivo",
    sinApo: "sin APO",
    pieSinApo: "<b>Sin APO</b>: sin driver APO, la ecualización solo se aplica dentro del reproductor.",
    lleva: (perfil) => `Ahora lleva «${perfil}»`,
  });
  const ICONO = '<svg class="ico-auri" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 1h6v1h1v1h1v5H9V3H8V2H4v1H3v5H1V3h1V2h1zM1 8h3v3H1zM8 8h3v3H8z"/></svg>';
  const ESLABON = '<svg class="ico-eslabon" viewBox="0 0 14 8" aria-hidden="true"><path fill-rule="evenodd" d="M1 1h6v1h1v4H7v1H1V6H0V2h1zM2 2v4h4V2z"/><path fill-rule="evenodd" d="M7 1h6v1h1v4h-1v1H7V6H6V2h1zM8 2v4h4V2z"/></svg>';

  const activo = $("escucha-activo");
  const listaPresets = $("peq-lista-presets");
  let datos = null;
  let abierto = null;   // el perfil con sus casillas desplegadas

  // Una salida lleva el perfil `nombre` si tiene su EQ guardada, encendida y con ese nombre.
  const llevaPerfil = (f, nombre) => f.guardada && f.activado && f.nombre === nombre;
  // Conectada y sin Equalizer APO (o sin APO instalado): fuera de Acracia suena sin la EQ.
  const sinApo = (f) => datos.en_windows && f.conectada && f.con_apo !== true;
  const salidasDe = (nombre) => (datos ? datos.filas.filter((f) => llevaPerfil(f, nombre)) : []);

  // La barra: la salida en uso (la de la lista o, si no está, la que dice Salida en la barra de reproducción).
  function pintarSalidaEnUso() {
    const actual = datos && datos.filas.find((f) => f.actual);
    const nombre = actual ? actual.salida : ($("lbl-salida") && $("lbl-salida").textContent.trim()) || "—";
    $("peq-salida-nombre").textContent = nombre;
    $("peq-salida").title = `Salida en uso: ${nombre}. Se cambia en Salida, en la barra de reproducción.`;
  }

  // En el menú Perfil, para la fila del perfil `nombre`: sus salidas y la tecla «Vincular» (enFila). Lo pinta peq.js
  // (pintarPresets); las casillas van en su propio menú, a la derecha (pintarPanel).
  window.escuchaVinculos = (nombre) => {
    if (!datos || !datos.activado) return { enFila: "" };
    const suyas = salidasDe(nombre);
    const resto = suyas.slice(FICHAS_MAX);
    const chips = suyas.length
      ? suyas.slice(0, FICHAS_MAX).map((f) => `<span class="vinc-salida" title="${esc(f.salida)}">${ICONO}<span class="t">${esc(f.salida)}</span></span>`).join("") +
        (resto.length ? `<span class="vinc-salida vinc-mas" title="${esc(resto.map((f) => f.salida).join(", "))}"><span class="t">+${resto.length}</span></span>` : "")
      : `<span class="vinc-nada">${TEXTO.sinVincular}</span>`;
    const esta = abierto === nombre;
    const enFila = `<span class="vinc-salidas">${chips}</span>` +
      `<button class="vinc-tk${esta ? " abierto" : ""}" type="button" data-vincular="${esc(nombre)}" aria-expanded="${esta}" aria-controls="peq-vincular" title="Elegir en qué salidas se pone solo «${esc(nombre)}»">${ESLABON}<span class="t">${TEXTO.vincular}</span><span class="flechita" aria-hidden="true">▸</span></button>`;
    return { enFila };
  };

  // Las salidas con su casilla. La salida en uso no se puede desmarcar (siempre lleva lo que suena); las demás, si
  // llevan otro perfil, lo dicen.
  function casillas(nombre) {
    const filas = datos.filas.map((f, i) => {
      const si = llevaPerfil(f, nombre);
      const otro = !si && f.guardada && f.activado && f.nombre ? TEXTO.lleva(f.nombre) : "";
      const estado = f.actual ? TEXTO.enUso : f.conectada ? "" : TEXTO.sinConectar;
      const fija = si && f.actual;

      const titulo = fija ? "Es la salida en uso: para quitárselo, carga otro perfil o cambia de salida"
        : si ? `Dejar de ponerlo en ${f.salida}` : f.actual ? `Cargarlo ya en ${f.salida}` : `Ponerlo solo al usar ${f.salida}`;
      // debajo del nombre, en gris: lo que lleva ahora y si no tiene APO
      const det = [otro && esc(otro), sinApo(f) && `<span class="sin-apo">${TEXTO.sinApo}</span>`].filter(Boolean).join(" · ");
      return `<li><button class="vinc-casilla${si ? " si" : ""}" type="button" role="menuitemcheckbox" aria-checked="${si}" data-salida="${i}" data-perfil="${esc(nombre)}"${fija ? " disabled" : ""} title="${esc(titulo)}">` +
        `<span class="marca" aria-hidden="true">${si ? "■" : "□"}</span><span class="nom">${esc(f.salida)}</span>` +
        `${estado ? `<span class="estado${f.actual ? " en-uso" : ""}">${estado}</span>` : ""}${det ? `<span class="det">${det}</span>` : ""}</button></li>`;
    }).join("") || `<li class="vinc-vacio">${TEXTO.sinSalidas}</li>`;
    const algunaSinApo = datos.filas.some(sinApo);
    return `<h3>${TEXTO.tituloSub}</h3><ul class="vinc-sub" role="menu" aria-label="Salidas de ${esc(nombre)}">${filas}</ul>` +
      (algunaSinApo ? `<p class="vinc-pie">${TEXTO.pieSinApo}</p>` : "");
  }

  // El menú de las casillas: a la derecha del menú Perfil, con su borde de arriba a la altura de la fila del perfil.
  const panel = $("peq-vincular");
  function pintarPanel() {
    const menu = $("peq-presets");
    const tk = abierto !== null && !menu.hidden && datos && datos.activado
      && [...listaPresets.querySelectorAll("button[data-vincular]")].find((b) => b.dataset.vincular === abierto);
    if (!tk) {
      panel.hidden = true;
      return;
    }
    panel.innerHTML = casillas(abierto);
    panel.hidden = false;
    const base = panel.offsetParent.getBoundingClientRect(), m = menu.getBoundingClientRect(), fila = tk.closest("li").getBoundingClientRect();
    const peq = $("peq").getBoundingClientRect();
    const izq = Math.max(peq.left + PANEL_MARGEN_PX, Math.min(m.right + PANEL_AIRE_PX, peq.right - PANEL_MARGEN_PX - panel.offsetWidth));
    const arriba = Math.max(peq.top + PANEL_MARGEN_PX, Math.min(fila.top, peq.bottom - PANEL_MARGEN_PX - panel.offsetHeight));
    panel.style.left = `${izq - base.left}px`;
    panel.style.top = `${arriba - base.top}px`;
  }
  // peq.js repinta la lista (al abrir, al vincular, al cargar): el menú de las casillas la sigue.
  new MutationObserver(pintarPanel).observe(listaPresets, { childList: true });
  window.addEventListener("resize", pintarPanel);

  function pintar() {
    if (!datos) return;
    activo.checked = datos.activado;
    pintarSalidaEnUso();
    if (!$("peq-presets").hidden && window.peqRepintarPresets) window.peqRepintarPresets();
  }

  async function cargar() {
    try {
      datos = await invoke("escucha_obtener");
      pintar();
    } catch (err) {
      avisar(String(err));
    }
  }
  window.escuchaCargar = cargar;

  activo.addEventListener("change", async () => {
    try {
      datos = await invoke("escucha_definir", { activado: activo.checked });
      pintar();
    } catch (err) {
      avisar(String(err));
      cargar();
    }
  });

  // Marcar o desmarcar una salida para un perfil.
  async function vincular(f, nombre, poner) {
    if (poner && f.actual) {
      // La salida en uso: se carga ya, por el PEQ, con el aviso de salto de volumen.
      if (window.peqCargarPreset) await window.peqCargarPreset(nombre);
      return cargar();
    }
    datos = await invoke(poner ? "escucha_asignar" : "escucha_olvidar", poner ? { clave: f.clave, preset: nombre } : { clave: f.clave });
    pintar();
    avisar(poner ? `«${nombre}» se pondrá solo en ${f.salida}` : `${f.salida}, sin vincular`);
  }

  // La tecla «Vincular» va antes que el clic de su fila, que cargaría el perfil (fase de captura).
  listaPresets.addEventListener("click", async (e) => {
    const tk = e.target.closest("button[data-vincular]");
    if (!tk) return;
    e.stopPropagation();
    abierto = abierto === tk.dataset.vincular ? null : tk.dataset.vincular;
    await cargar();
    if (window.peqRepintarPresets) window.peqRepintarPresets();
  }, true);
  // Las casillas. El clic no sigue hasta el documento, que cerraría el menú Perfil.
  panel.addEventListener("click", async (e) => {
    e.stopPropagation();
    const caja = e.target.closest("button[data-salida]");
    const f = caja && datos && datos.filas[Number(caja.dataset.salida)];
    if (!f) return;
    try {
      await vincular(f, caja.dataset.perfil, caja.getAttribute("aria-checked") !== "true");
    } catch (err) {
      avisar(String(err));
      cargar();
    }
  });

  // Al abrir el menú Perfil, los vínculos al día; al cerrarlo, las casillas se pliegan.
  $("peq-btn-presets").addEventListener("click", () => { if (!$("peq-presets").hidden) cargar(); });
  new MutationObserver(() => { if ($("peq-presets").hidden) { abierto = null; pintarPanel(); } })
    .observe($("peq-presets"), { attributes: true, attributeFilter: ["hidden"] });

  // Se lee al abrir el ecualizador y, con él abierto, al cambiar de salida.
  const siAbierto = () => { if ($("peq").offsetParent) cargar(); };
  const abrirPeq = window.peqAbrir;
  if (abrirPeq) window.peqAbrir = async (...a) => { const r = await abrirPeq(...a); cargar(); return r; };
  $("dispositivo").addEventListener("change", () => setTimeout(siAbierto, CAMBIO_DISPOSITIVO_MS));
  if (window.__TAURI__ && window.__TAURI__.event) window.__TAURI__.event.listen("peq-salida", siAbierto);
  // El interruptor de Opciones, al día al abrirlas.
  new MutationObserver(() => { if ($("dialogo-opciones").open) cargar(); })
    .observe($("dialogo-opciones"), { attributes: true, attributeFilter: ["open"] });
})();
