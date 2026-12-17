// Recorrer la biblioteca con comodidad:
//  · arrastrar con el ratón para desplazar (como en Roon): la rejilla de álbumes, la lista de pistas del álbum y la
//    tabla de pistas. Al soltar sigue por inercia hasta frenar o recibir otra entrada.
//  · índice A–Z al lado de la rejilla: salta al primer álbum de esa letra según el orden elegido (artista sin
//    «The», o álbum); se puede pulsar o recorrer arrastrando;
//  · barra inferior reducida: al ponerte a buscar en la biblioteca (rueda, arrastre, índice, teclear o flechas), la
//    barra de reproducción se encoge a una sola fila (mandos, título, recorrido y reloj) para dejar más sitio a
//    la rejilla; vuelve a su tamaño a los 4 s de dejar de recorrerla, al salir de la biblioteca o con la tecla ▲.
//    En el ecualizador va reducida siempre: la ▲ la despliega y se encoge otra vez al volver a tocar el ecualizador.
"use strict";

(() => {
  const TRANSICION_BARRA_MS = 260;
  const UMBRAL_ARRASTRE_PX = 6;
  const MUESTRAS_VELOCIDAD = 6;
  const PAUSA_SIN_INERCIA_MS = 80;
  const PASO_MAXIMO_MS = 40;
  const VELOCIDAD_MAXIMA = 3; // píxeles por milisegundo
  const VELOCIDAD_INICIO = 0.1;
  const VELOCIDAD_FIN = 0.03;
  const RETENCION_POR_CUADRO = 0.94;
  const CUADRO_MS = 16;
  const ESPERA_BARRA_MINI_MS = 4000;   // la barra reducida vuelve a su tamaño tras este rato sin recorrer
  const INDICE_MARGEN_ARRIBA_PX = 8;   // el índice A–Z, algo por debajo del borde de la rejilla…
  const INDICE_MARGEN_ABAJO_PX = 24;   // …y sin llegar a la fila que se apaga abajo
  const ALTO_LETRA_APRETADO_PX = 13;   // con menos alto por letra, una sí y otra no
  const ALTO_LETRA_CORTO_PX = 5;       // con menos aún, solo puntos
  const SONDA_LETRA_PX = 20;           // la letra que se ilumina es la del álbum a esta altura de la rejilla

  const win = $("win"), lib = $("lib"), rejilla = $("albumes");
  const enLib = () => win.dataset.vista === "lib";

  // ================================================================ arrastrar para desplazar
  function arrastre(el, alEmpezar) {
    let ini = null, arrastrando = false, marcas = [], anima = 0;
    function parar() {
      cancelAnimationFrame(anima);
      anima = 0;
      el.classList.remove("arrastrando");
    }
    // La rueda y el teclado siempre ganan a una inercia anterior.
    el.addEventListener("wheel", parar, { passive: true });
    el.addEventListener("keydown", parar);
    el.addEventListener("pointerdown", (e) => {
      parar();
      if (e.pointerType !== "mouse" || e.button !== 0) return;
      // la barra de desplazamiento y los campos siguen a lo suyo
      if (e.clientX - el.getBoundingClientRect().left >= el.clientWidth || e.target.closest("input, select, textarea")) return;
      ini = { y: e.clientY, top: el.scrollTop, id: e.pointerId };
      arrastrando = false;
      marcas = [{ y: e.clientY, t: e.timeStamp }];
    });
    el.addEventListener("pointermove", (e) => {
      if (!ini || e.pointerId !== ini.id) return;
      if (!(e.buttons & 1)) return cancelar();
      const dy = e.clientY - ini.y;
      if (!arrastrando) {
        if (Math.abs(dy) < UMBRAL_ARRASTRE_PX) return;
        arrastrando = true;
        el.setPointerCapture(e.pointerId);
        el.classList.add("arrastrando");
      }
      if (alEmpezar) alEmpezar();
      el.scrollTop = ini.top - dy;
      marcas.push({ y: e.clientY, t: e.timeStamp });
      if (marcas.length > MUESTRAS_VELOCIDAD) marcas.shift();
    });
    const soltar = (e) => {
      if (!ini || e.pointerId !== ini.id) return;
      ini = null;
      if (!arrastrando) return;
      arrastrando = false;
      // el clic que llega al soltar no abre nada
      const tragar = (c) => { c.stopPropagation(); c.preventDefault(); };
      el.addEventListener("click", tragar, { capture: true, once: true });
      setTimeout(() => el.removeEventListener("click", tragar, { capture: true }), 0);
      // inercia: sigue a la velocidad de los últimos movimientos y frena
      const a = marcas[0], b = marcas[marcas.length - 1];
      const velocidad = b.t > a.t && e.timeStamp - b.t < PAUSA_SIN_INERCIA_MS ? (b.y - a.y) / (b.t - a.t) : 0;
      let v = Math.max(-VELOCIDAD_MAXIMA, Math.min(VELOCIDAD_MAXIMA, velocidad));
      let antes = performance.now();
      const paso = (ahora) => {
        const dt = Math.max(0, Math.min(PASO_MAXIMO_MS, ahora - antes));
        antes = ahora;
        el.scrollTop -= v * dt;
        v *= Math.pow(RETENCION_POR_CUADRO, dt / CUADRO_MS);
        if (Math.abs(v) > VELOCIDAD_FIN) anima = requestAnimationFrame(paso);
        else parar();
      };
      if (Math.abs(v) > VELOCIDAD_INICIO) anima = requestAnimationFrame(paso);
      else parar();
    };
    el.addEventListener("pointerup", soltar);
    const cancelar = () => { ini = null; arrastrando = false; parar(); };
    el.addEventListener("pointercancel", cancelar);
    el.addEventListener("lostpointercapture", () => { if (ini) cancelar(); });
    window.addEventListener("pointerup", soltar);
    window.addEventListener("blur", cancelar);
  }

  // ================================================================ índice A–Z
  const LETRAS = ["#", ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"];
  const indice = document.createElement("nav");
  indice.className = "indice";
  indice.id = "indice";
  indice.setAttribute("aria-label", "Índice alfabético");
  indice.innerHTML = LETRAS.map((l) => `<b data-l="${l}">${l}</b>`).join("");
  lib.appendChild(indice);
  const marcasLetra = new Map([...indice.children].map((b) => [b.dataset.l, b]));
  const primera = new Map(); // letra → posición en la colección filtrada
  let indexada = null;

  function letraDe(a) {
    const s = typeof ordenLib !== "undefined" && ordenLib.por === "album" ? a.album : sinThe(a.artista);
    const c = normalizar(s).trim().charAt(0).toUpperCase();
    return c >= "A" && c <= "Z" ? c : "#";
  }
  function pintarIndice() {
    const lista = window.albumesOrdenados();
    const ver = enLib() && !rejilla.hidden && lista.length > 0;
    indice.hidden = !ver;
    lib.classList.toggle("con-indice", ver);
    if (!ver) { indexada = null; primera.clear(); return; }
    // a la altura de la rejilla (debajo de la barra de búsqueda), sin llegar a la fila que se apaga abajo
    indice.style.top = `${rejilla.offsetTop + INDICE_MARGEN_ARRIBA_PX}px`;
    indice.style.bottom = `${Math.max(0, lib.clientHeight - rejilla.offsetTop - rejilla.offsetHeight) + INDICE_MARGEN_ABAJO_PX}px`;
    if (indexada !== lista) {
      primera.clear();
      indexada = lista;
      lista.forEach((a, i) => {
        const l = letraDe(a);
        if (!primera.has(l)) primera.set(l, i);
      });
    }
    for (const [l, m] of marcasLetra) m.classList.toggle("hay", primera.has(l));
    // con poco alto, una letra sí y otra no (las de en medio quedan como puntos)
    const alto = indice.clientHeight / LETRAS.length;
    indice.classList.toggle("apretado", alto < ALTO_LETRA_APRETADO_PX);
    indice.classList.toggle("corto", alto < ALTO_LETRA_CORTO_PX);
    letraActual();
  }
  // Solo cambiar las dos marcas afectadas al cruzar de inicial.
  let letraIluminada = null;
  function letraActual() {
    if (indice.hidden) return;
    const b = primeroBajo($("rejilla"), rejilla.getBoundingClientRect().top + SONDA_LETRA_PX);
    const a = b && window.albumesOrdenados()[Number(b.dataset.pos)];
    const letra = a ? letraDe(a) : null;
    if (letra === letraIluminada) return;
    marcasLetra.get(letraIluminada)?.classList.remove("on");
    marcasLetra.get(letra)?.classList.add("on");
    letraIluminada = letra;
  }
  function irA(l) {
    // si no hay álbumes con esa letra, la siguiente que haya (o la anterior)
    const i = LETRAS.indexOf(l);
    const orden = [...LETRAS.slice(i), ...LETRAS.slice(0, i).reverse()];
    const letra = orden.find(x => primera.has(x));
    if (letra === undefined) return;
    window.irAlbum(primera.get(letra), true);
    letraActual();
  }
  function letraEn(y) {
    const r = indice.getBoundingClientRect();
    const i = Math.max(0, Math.min(LETRAS.length - 1, Math.floor(((y - r.top) / r.height) * LETRAS.length)));
    return LETRAS[i];
  }
  let recorriendo = null;
  indice.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    recorriendo = e.pointerId;
    indice.setPointerCapture(e.pointerId);
    indice.classList.add("activo");
    navegando();
    irA(letraEn(e.clientY));
  });
  indice.addEventListener("pointermove", (e) => { if (recorriendo === e.pointerId) irA(letraEn(e.clientY)); });
  const fin = (e) => { if (recorriendo !== e.pointerId) return; recorriendo = null; indice.classList.remove("activo"); };
  indice.addEventListener("pointerup", fin);
  indice.addEventListener("pointercancel", fin);

  let letraPedida = 0;
  rejilla.addEventListener("scroll", () => { if (!letraPedida) letraPedida = requestAnimationFrame(() => { letraPedida = 0; letraActual(); }); }, { passive: true });
  new ResizeObserver(pintarIndice).observe(rejilla);
  // la rejilla se repinta al cargar, filtrar u ordenar
  rejilla.addEventListener("coleccion", pintarIndice);
  new MutationObserver(pintarIndice).observe(rejilla, { attributes: true, attributeFilter: ["hidden"] });

  // ================================================================ teclas que se hunden
  // .mando y .tk se desplazan al pulsarlas (8×6 px y 3 px). Si se pulsaba cerca del borde de arriba o de la
  // izquierda, al hundirse la tecla se iba de debajo del puntero, el «soltar» caía fuera y el clic se perdía
  // (pasaba sobre todo con la ▲ pequeña de la barra reducida). Con la captura, el soltar va siempre a la tecla.
  document.addEventListener("pointerdown", (e) => {
    const k = e.button === 0 && e.target.closest && e.target.closest(".mando, .tk");
    if (!k || k.disabled) return;
    try { k.setPointerCapture(e.pointerId); } catch (_) { /* sin captura: como antes */ }
  }, true);

  // ================================================================ barra inferior reducida
  const barra = document.querySelector(".transport");
  let animT = 0;
  function barraMini(si) {
    if (win.classList.contains("barra-mini") === si) return;
    clearTimeout(animT);
    barra.style.height = "";
    const h0 = barra.offsetHeight;
    win.classList.toggle("barra-mini", si);
    const h1 = barra.offsetHeight;
    // de un alto al otro a saltos, y el contenido nuevo aparece en escalones
    barra.style.height = `${h0}px`;
    barra.classList.add("cambia");
    void barra.offsetHeight;
    barra.style.height = `${h1}px`;
    animT = setTimeout(() => { barra.style.height = ""; barra.classList.remove("cambia"); }, TRANSICION_BARRA_MS);
  }
  window.barraMini = barraMini;
  // en la barra reducida, una tecla al final la devuelve a su tamaño sin salir de la biblioteca
  const crece = document.createElement("button");
  crece.className = "mando crece";
  crece.id = "btn-crece";
  crece.title = "Barra completa";
  crece.setAttribute("aria-label", "Barra completa");
  crece.innerHTML = '<svg class="ico" viewBox="0 0 12 12" aria-hidden="true"><path class="surco" d="M5 3h2v1h1v1h1v1h1v1h1v1H1V7h1V6h1V5h1V4h1z"/></svg>';
  // Siempre en el extremo derecho de la barra: en la biblioteca, al final del pozo; en el ecualizador, después de
  // «Aplicar a» (que va fuera del pozo). Así la misma tecla está en el mismo sitio en los dos.
  const colocarCrece = () => {
    const destino = win.dataset.vista === "peq" ? barra : barra.querySelector(".pisos");
    if (crece.parentElement !== destino) destino.appendChild(crece);
  };
  colocarCrece();
  new MutationObserver(colocarCrece).observe(win, { attributes: true, attributeFilter: ["data-vista"] });
  crece.addEventListener("click", () => { clearTimeout(quietoT); barraMini(false); });
  // «estás buscando algo»: cualquier forma de recorrer la biblioteca
  // y unos segundos después de dejar de recorrerla, vuelve sola a su tamaño
  let quietoT = 0;
  function vigilar() {
    clearTimeout(quietoT);
    if (win.classList.contains("barra-mini") && enLib()) quietoT = setTimeout(() => { if (enLib()) barraMini(false); }, ESPERA_BARRA_MINI_MS);
  }
  function navegando() { if (enLib()) barraMini(true); vigilar(); }
  rejilla.addEventListener("scroll", vigilar, { passive: true });
  $("tabla-caja").addEventListener("scroll", vigilar, { passive: true });
  lib.addEventListener("wheel", navegando, { passive: true });
  $("buscar").addEventListener("input", () => { if ($("buscar").value) navegando(); });
  rejilla.addEventListener("keydown", (e) => { if (/^Arrow|^Page|^Home$|^End$/.test(e.key)) navegando(); });
  $("tabla-caja").addEventListener("keydown", (e) => { if (/^Arrow|^Page/.test(e.key)) navegando(); });
  // al salir de la biblioteca, la barra vuelve a su tamaño; en el ecualizador va reducida (sus ajustes, como
  // «Aplicar la EQ a», están en su propia pantalla): la ▲ la despliega y vuelve a encogerse en cuanto se toca el
  // ecualizador otra vez, igual que en la biblioteca al ponerse a recorrerla
  let vistaVista = win.dataset.vista;
  new MutationObserver(() => {
    const dePeQ = vistaVista === "peq";
    vistaVista = win.dataset.vista;
    if (vistaVista === "peq") { clearTimeout(quietoT); barraMini(true); }
    else if (!enLib() || dePeQ) { clearTimeout(quietoT); barraMini(false); }
    pintarIndice();
  }).observe(win, { attributes: true, attributeFilter: ["data-vista"] });

  const peq = $("peq");
  const ajustandoEq = () => { if (win.dataset.vista === "peq") barraMini(true); };
  peq.addEventListener("pointerdown", ajustandoEq);
  peq.addEventListener("wheel", ajustandoEq, { passive: true });

  arrastre(rejilla, navegando);
  arrastre($("tabla-caja"), navegando);
  const lista = document.querySelector("#ahora .tracks");
  if (lista) arrastre(lista);
})();
