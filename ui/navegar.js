// Recorrer la biblioteca con comodidad:
//  · arrastrar con el ratón para desplazar (como en Roon): la rejilla de álbumes, la lista de pistas del álbum y la
//    tabla de pistas. Un arrastre de menos de 6 px sigue siendo un clic; al soltar sigue por inercia y la rejilla
//    se asienta en una fila entera;
//  · índice A–Z al lado de la rejilla: salta al primer álbum de esa letra según el orden elegido (artista sin
//    «The», o álbum); se puede pulsar o recorrer arrastrando;
//  · barra inferior reducida: al ponerte a buscar en la biblioteca (rueda, arrastre, índice, teclear o flechas), la
//    barra de reproducción se encoge a una sola fila (mandos, título, recorrido y reloj) para dejar más sitio a
//    la rejilla; vuelve a su tamaño a los 4 s de dejar de recorrerla, al salir de la biblioteca o con la tecla ▲.
"use strict";

(() => {
  const win = $("win"), lib = $("lib"), rejilla = $("albumes");
  const enLib = () => win.dataset.vista === "lib";

  // ================================================================ arrastrar para desplazar
  function arrastre(el, alEmpezar) {
    let ini = null, arrastrando = false, marcas = [], anima = 0;
    el.addEventListener("pointerdown", (e) => {
      if (e.pointerType !== "mouse" || e.button !== 0) return;
      // la barra de desplazamiento y los campos siguen a lo suyo
      if (e.offsetX >= el.clientWidth || e.target.closest("input, select, textarea")) return;
      cancelAnimationFrame(anima);
      if (el.classList.contains("arrastrando")) asentar(el);
      ini = { y: e.clientY, top: el.scrollTop, id: e.pointerId };
      arrastrando = false;
      marcas = [{ y: e.clientY, t: e.timeStamp }];
    });
    el.addEventListener("pointermove", (e) => {
      if (!ini || e.pointerId !== ini.id) return;
      const dy = e.clientY - ini.y;
      if (!arrastrando) {
        if (Math.abs(dy) < 6) return;
        arrastrando = true;
        el.setPointerCapture(e.pointerId);
        el.classList.add("arrastrando");
      }
      if (alEmpezar) alEmpezar();
      el.scrollTop = ini.top - dy;
      marcas.push({ y: e.clientY, t: e.timeStamp });
      if (marcas.length > 6) marcas.shift();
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
      let v = b.t - a.t > 0 && e.timeStamp - b.t < 80 ? (b.y - a.y) / (b.t - a.t) : 0; // px/ms
      let antes = performance.now();
      const paso = (ahora) => {
        const dt = Math.min(40, ahora - antes);
        antes = ahora;
        el.scrollTop -= v * dt;
        v *= Math.pow(0.94, dt / 16);
        if (Math.abs(v) > 0.03) anima = requestAnimationFrame(paso);
        else asentar(el);
      };
      if (Math.abs(v) > 0.1) anima = requestAnimationFrame(paso);
      else asentar(el);
    };
    el.addEventListener("pointerup", soltar);
    el.addEventListener("pointercancel", soltar);
  }
  // vuelve el ajuste por filas: la rejilla se asienta en la fila más cercana
  function asentar(el) {
    el.classList.remove("arrastrando");
    el.scrollTo({ top: el.scrollTop, behavior: "smooth" });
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
  let primera = new Map(); // letra → primer botón de la rejilla con esa letra

  function letraDe(a) {
    const s = typeof ordenLib !== "undefined" && ordenLib.por === "album" ? a.album : sinThe(a.artista);
    const c = normalizar(s).trim().charAt(0).toUpperCase();
    return c >= "A" && c <= "Z" ? c : "#";
  }
  function pintarIndice() {
    const ver = enLib() && !rejilla.hidden && rejilla.childElementCount > 0;
    indice.hidden = !ver;
    lib.classList.toggle("con-indice", ver);
    if (!ver) return;
    // a la altura de la rejilla (debajo de la barra de búsqueda), sin llegar a la fila que se apaga abajo
    indice.style.top = `${rejilla.offsetTop + 8}px`;
    indice.style.bottom = `${Math.max(0, lib.clientHeight - rejilla.offsetTop - rejilla.offsetHeight) + 24}px`;
    const albs = window.gruposAlbumes ? window.gruposAlbumes() : [];
    primera = new Map();
    for (const b of rejilla.children) {
      const a = albs[Number(b.dataset.k)];
      if (!a) continue;
      const l = letraDe(a);
      if (!primera.has(l)) primera.set(l, b);
    }
    for (const [l, m] of marcasLetra) m.classList.toggle("hay", primera.has(l));
    // con poco alto, una letra sí y otra no (las de en medio quedan como puntos)
    const alto = indice.clientHeight / LETRAS.length;
    indice.classList.toggle("apretado", alto < 13);
    indice.classList.toggle("corto", alto < 5);
    letraActual();
  }
  // la letra de la primera fila que se ve, encendida
  function letraActual() {
    if (indice.hidden) return;
    const b = primeroBajo(rejilla, rejilla.getBoundingClientRect().top + 20);
    const albs = window.gruposAlbumes ? window.gruposAlbumes() : [];
    const a = b && albs[Number(b.dataset.k)], l = a ? letraDe(a) : null;
    for (const [k, m] of marcasLetra) m.classList.toggle("on", k === l);
  }
  function irA(l) {
    // si no hay álbumes con esa letra, la siguiente que haya (o la anterior)
    const i = LETRAS.indexOf(l);
    const orden = [...LETRAS.slice(i), ...LETRAS.slice(0, i).reverse()];
    const destino = orden.map((x) => primera.get(x)).find(Boolean);
    if (!destino) return;
    const top = destino.getBoundingClientRect().top - rejilla.getBoundingClientRect().top + rejilla.scrollTop - 16;
    rejilla.scrollTo({ top: Math.max(0, top), behavior: "instant" });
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
  new MutationObserver(pintarIndice).observe(rejilla, { childList: true, attributes: true, attributeFilter: ["hidden"] });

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
    animT = setTimeout(() => { barra.style.height = ""; barra.classList.remove("cambia"); }, 260);
  }
  window.barraMini = barraMini;
  // en la barra reducida, una tecla al final la devuelve a su tamaño sin salir de la biblioteca
  const crece = document.createElement("button");
  crece.className = "mando crece";
  crece.id = "btn-crece";
  crece.title = "Barra completa";
  crece.setAttribute("aria-label", "Barra completa");
  crece.innerHTML = '<svg class="ico" viewBox="0 0 12 12" aria-hidden="true"><path class="surco" d="M5 3h2v1h1v1h1v1h1v1h1v1H1V7h1V6h1V5h1V4h1z"/></svg>';
  barra.querySelector(".pisos").appendChild(crece);
  crece.addEventListener("click", () => { clearTimeout(quietoT); barraMini(false); });
  // «estás buscando algo»: cualquier forma de recorrer la biblioteca
  // y unos segundos después de dejar de recorrerla, vuelve sola a su tamaño
  const ESPERA = 4000;
  let quietoT = 0;
  function vigilar() {
    clearTimeout(quietoT);
    if (win.classList.contains("barra-mini") && enLib()) quietoT = setTimeout(() => { if (enLib()) barraMini(false); }, ESPERA);
  }
  function navegando() { if (enLib()) barraMini(true); vigilar(); }
  rejilla.addEventListener("scroll", vigilar, { passive: true });
  $("tabla-caja").addEventListener("scroll", vigilar, { passive: true });
  lib.addEventListener("wheel", navegando, { passive: true });
  $("buscar").addEventListener("input", () => { if ($("buscar").value) navegando(); });
  rejilla.addEventListener("keydown", (e) => { if (/^Arrow|^Page|^Home$|^End$/.test(e.key)) navegando(); });
  $("tabla-caja").addEventListener("keydown", (e) => { if (/^Arrow|^Page/.test(e.key)) navegando(); });
  // al salir de la biblioteca, la barra vuelve a su tamaño; en el ecualizador va siempre reducida (sus
  // ajustes, como «Aplicar la EQ a», están en su propia pantalla)
  let vistaVista = win.dataset.vista;
  new MutationObserver(() => {
    const dePeQ = vistaVista === "peq";
    vistaVista = win.dataset.vista;
    if (vistaVista === "peq") { clearTimeout(quietoT); barraMini(true); }
    else if (!enLib() || dePeQ) { clearTimeout(quietoT); barraMini(false); }
    pintarIndice();
  }).observe(win, { attributes: true, attributeFilter: ["data-vista"] });

  arrastre(rejilla, navegando);
  arrastre($("tabla-caja"), navegando);
  const lista = document.querySelector("#ahora .tracks");
  if (lista) arrastre(lista);
})();
