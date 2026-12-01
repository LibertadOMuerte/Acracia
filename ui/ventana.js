// Barra de título propia, estilo Windows 98 (la de Windows está quitada en tauri.conf.json con
// "decorations": false). Arrastrar la barra mueve la ventana y el doble clic la maximiza
// (data-tauri-drag-region); los botones minimizan, maximizan/restauran y cierran. Cerrar pasa por
// el CloseRequested de siempre, así que «Al cerrar, seguir en la bandeja» sigue valiendo.
(() => {
  const barra = document.getElementById("titulo-barra");
  if (!barra) return;
  let w = null;
  try {
    w = window.__TAURI__ && window.__TAURI__.window ? window.__TAURI__.window.getCurrentWindow() : null;
  } catch (_) { w = null; }
  const fallo = (e) => console.error("ventana:", e);
  const btnMax = document.getElementById("ti-max");

  document.getElementById("ti-min").addEventListener("click", () => { if (w) w.minimize().catch(fallo); });
  btnMax.addEventListener("click", () => { if (w) w.toggleMaximize().catch(fallo); });
  document.getElementById("ti-cerrar").addEventListener("click", () => { if (w) w.close().catch(fallo); });
  // Los botones no deben robar el foco del teclado a la pantalla al pulsarlos con el ratón.
  for (const b of barra.querySelectorAll(".vt-b")) b.addEventListener("mousedown", (e) => e.preventDefault());

  // Maximizada: el botón pasa a «Restaurar» (dos ventanitas) y se quita el borde de la ventana.
  async function estado() {
    if (!w) return;
    try {
      const m = await w.isMaximized();
      document.documentElement.toggleAttribute("data-maximizada", m);
      btnMax.title = m ? "Restaurar" : "Maximizar";
      btnMax.setAttribute("aria-label", btnMax.title);
    } catch (e) { fallo(e); }
  }
  if (w) {
    estado();
    w.onResized(estado).catch(fallo);
  }

  // Ventana sin foco: título apagado, como en Windows 98.
  const foco = () => barra.classList.toggle("inactiva", !document.hasFocus());
  window.addEventListener("focus", foco);
  window.addEventListener("blur", foco);
  foco();
})();

// ¿Se ve la ventana? Oculta en la bandeja o minimizada, no: lo que solo es para mirar (fondo animado, disco,
// medidores) se para y los sondeos de la interfaz van despacio. WebView2 no siempre lo avisa al minimizar
// (document.hidden sigue en false), así que se pregunta a la ventana cada vez que cambia de tamaño o de foco.
// Al volver a verse se lanza el evento «ventana-visible» para ponerse al día enseguida; al dejar de verse,
// «ventana-oculta», y la raíz lleva la clase «oculta» (las animaciones de CSS se paran).
// `mientrasVisible(fn, ms)`: un setInterval que no corre mientras no se ve (ni despierta al equipo).
(() => {
  let w = null;
  try {
    w = window.__TAURI__ && window.__TAURI__.window ? window.__TAURI__.window.getCurrentWindow() : null;
  } catch (_) { w = null; }
  let visible = true, turno = 0;
  const se = () => visible && !document.hidden;
  window.ventanaVisible = se;
  let visto = se();
  const comprobar = () => {
    const ahora = se();
    if (ahora === visto) return;
    visto = ahora;
    document.documentElement.classList.toggle("oculta", !ahora);
    window.dispatchEvent(new Event(ahora ? "ventana-visible" : "ventana-oculta"));
  };
  window.mientrasVisible = (fn, ms) => {
    let t = 0;
    const poner = () => { if (!t && se()) t = setInterval(fn, ms); };
    window.addEventListener("ventana-visible", poner);
    window.addEventListener("ventana-oculta", () => { clearInterval(t); t = 0; });
    poner();
  };
  function poner(v) {
    visible = v;
    comprobar();
  }
  async function revisar() {
    if (!w) return;
    const yo = ++turno;
    try {
      const [vis, min] = await Promise.all([w.isVisible(), w.isMinimized()]);
      if (yo === turno) poner(vis && !min);
    } catch (_) { /* sin respuesta: se queda como estaba */ }
  }
  document.addEventListener("visibilitychange", comprobar);
  window.addEventListener("focus", () => poner(true));   // con el foco, se ve seguro
  window.addEventListener("blur", revisar);
  if (w) {
    w.onResized(revisar).catch(() => {});
    w.onFocusChanged(revisar).catch(() => {});
  }
})();
