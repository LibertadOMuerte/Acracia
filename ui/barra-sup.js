// Barra superior: el campo del filtro dice dónde estás, y eso mismo es la tecla que abre el menú con banda
// (vista, artista ›, género ›, listas); detrás se escribe el filtro y al final va la cuenta (el mapa de suelo lo pinta
// mapa.js). Al lado, el orden y el formato. El menú no hace nada por su cuenta: pulsa los mandos de siempre, que siguen
// en la página ocultos (#btn-vista, #lib-albumes, #lib-pistas, #vista, #btn-lista-*), así que consola.js y
// biblioteca.js no cambian.
"use strict";

(function () {
  const CONFIRMAR_VACIADO_MS = 3000;
  const LETRA_EN_CLAVE_MS = 90;   // lo que tarda en resolverse cada letra escrita en BUSCAR (antes sale como símbolo)
  const ACTUALIZAR_MENU_MS = 50;

  const tecla = $("btn-biblioteca"), menu = $("menu-biblioteca"), donde = $("sup-donde"), buscar = $("buscar");
  const sleeve = $("sleeve"), sel = $("vista"), cuenta = $("lib-cuenta");
  const ficha = $("ficha-filtro"), fichaTipo = $("ficha-filtro-tipo"), fichaNom = $("ficha-filtro-nom");
  const TIPO_FILTRO = Object.freeze({ artista: "Artista", genero: "Género" });
  const cuentaSup = $("sup-cuenta"), cuentaN = cuentaSup.querySelector(".n"), cuentaTotal = cuentaSup.querySelector("small");
  const enLib = () => sleeve.dataset.view === "lib";

  // ---------- el visor: dónde estás y cuántos discos (o pistas) ves de cuántos ----------
  function pintarDonde() {
    const partes = [];
    if (listaActual && listaActual.historial) partes.push("Historial");
    else if (sel.selectedIndex > 0) partes.push(sel.options[sel.selectedIndex].textContent);
    // un artista o un género elegido va en su ficha, junto al dónde: «ARTISTA | nombre | ✕»
    const f = window.filtroLib && window.filtroLib();
    ficha.hidden = !f;
    if (f) {
      const tipo = TIPO_FILTRO[f.tipo] || f.tipo;
      if (fichaTipo.textContent !== tipo) fichaTipo.textContent = tipo;
      if (fichaNom.textContent !== f.valor) fichaNom.textContent = fichaNom.title = f.valor;
    }
    if (!partes.length) partes.push("Toda la biblioteca");
    const t = partes.join(" · ");
    if (donde.textContent !== t) donde.textContent = t;
    pintarCuenta();
  }
  // La cuenta, grande como el reloj de abajo: «9 / 175»; en el color del campo si el filtro deja fuera algo.
  function pintarCuenta() {
    const c = window.cuentaLib && window.cuentaLib();
    const n = c ? String(c.n) : "", total = c ? `/ ${c.total}` : "";
    if (cuentaN.textContent !== n) cuentaN.textContent = n;
    if (cuentaTotal.textContent !== total) cuentaTotal.textContent = total;
    cuentaSup.classList.toggle("filtrada", !!c && c.n < c.total);
    cuentaSup.title = c ? `${c.n} de ${c.total} ${c.unidad}` : "";
  }
  window.pintarDonde = pintarDonde;

  // ---------- lo escrito se descifra, como los datos de lo que suena (consola.js `descifrar`) ----------
  // El campo de verdad (#buscar) sigue llevando el teclado, la selección y el portapapeles, pero su texto y su cursor
  // son transparentes: encima, #buscar-eco repite lo escrito. Cada letra nueva sale primero como un símbolo tenue y se
  // resuelve (si se pegan varias, de izquierda a derecha); el cursor y lo seleccionado van en bloque, como en una terminal.
  const eco = $("buscar-eco"), ecoTx = eco.querySelector(".tx");
  let escrito = [], resuelve = [], glifos = [], cambioGlifos = -Infinity, ecoPedido = 0;   // resuelve[i]: cuándo (0 = ya)
  // Compara con lo que había: lo igual al principio y al final se queda; lo de en medio es nuevo y entra en clave.
  function sincronizarEco(ahora) {
    const b = [...buscar.value], a = escrito;
    if (b.join("") === a.join("")) return;
    let ini = 0, fin = 0;
    while (ini < a.length && ini < b.length && a[ini] === b[ini]) ini++;
    while (fin < a.length - ini && fin < b.length - ini && a[a.length - 1 - fin] === b[b.length - 1 - fin]) fin++;
    const nuevas = b.length - ini - fin, D = window.DESCIFRADO;
    const paso = nuevas > 1 ? Math.min(D.MS_POR_LETRA, D.MAX_MS / nuevas) : 0;
    const entran = Array.from({ length: nuevas }, (_, k) => (window.sinMovimiento ? 0 : ahora + LETRA_EN_CLAVE_MS + k * paso));
    resuelve = [...resuelve.slice(0, ini), ...entran, ...resuelve.slice(resuelve.length - fin)];
    escrito = b;
  }
  function pintarEco(ahora) {
    ecoPedido = 0;
    sincronizarEco(ahora);
    eco.hidden = !escrito.length;
    if (!escrito.length) return;
    const D = window.DESCIFRADO;
    if (ahora - cambioGlifos >= D.CAMBIO_MS || glifos.length !== escrito.length) {
      cambioGlifos = ahora;
      glifos = escrito.map(() => D.GLIFOS[Math.floor(Math.random() * D.GLIFOS.length)]);
    }
    // cursor y selección, en letras (no en unidades de UTF-16)
    const enfocado = document.activeElement === buscar, v = buscar.value;
    const desde = [...v.slice(0, buscar.selectionStart)].length, hasta = [...v.slice(0, buscar.selectionEnd)].length;
    const enBloque = (i) => enfocado && (desde === hasta ? i === desde : i >= desde && i < hasta);
    const trozos = [];   // [clase, texto], juntando las letras seguidas de la misma clase
    const poner = (clase, t) => {
      const u = trozos[trozos.length - 1];
      if (u && u[0] === clase) u[1] += t;
      else trozos.push([clase, t]);
    };
    let enClave = false;
    escrito.forEach((c, i) => {
      const clave = resuelve[i] > ahora && c !== " ";
      enClave = enClave || clave;
      poner([clave ? "clave" : "", enBloque(i) ? "bloque" : ""].filter(Boolean).join(" "), clave ? glifos[i] : c);
    });
    if (enfocado && desde === hasta && desde === escrito.length) poner("bloque fin", " ");
    ecoTx.replaceChildren(...trozos.map(([clase, t]) => {
      if (!clase) return document.createTextNode(t);
      const s = document.createElement("span");
      s.className = clase;
      s.textContent = t;
      return s;
    }));
    ecoTx.style.transform = `translateX(${-buscar.scrollLeft}px)`;   // si no cabe, se desplaza con el campo
    if (enClave) pedirEco();
  }
  function pedirEco() {
    if (!ecoPedido) ecoPedido = requestAnimationFrame(pintarEco);
  }
  for (const ev of ["input", "keydown", "keyup", "select", "selectionchange", "focus", "blur", "scroll", "pointerdown", "pointerup"]) buscar.addEventListener(ev, pedirEco);
  buscar.addEventListener("pointermove", (e) => { if (e.buttons) pedirEco(); });
  document.addEventListener("selectionchange", pedirEco);
  buscar.closest(".campo-buscar").classList.add("vivo");
  pedirEco();
  new MutationObserver(pintarDonde).observe(cuenta, { childList: true, characterData: true, subtree: true });
  new MutationObserver(pintarDonde).observe(sel, { childList: true, subtree: true, attributes: true });
  sel.addEventListener("change", pintarDonde);
  // Escribir en el filtro desde la reproducción lleva a la biblioteca.
  buscar.addEventListener("focus", () => { if (!enLib() && window.consolaVista) window.consolaVista("lib"); });
  // «✕» de la ficha: quita el filtro de artista o género de un clic (como Esc con el campo vacío).
  $("quitar-filtro-lib").addEventListener("click", () => window.ponerFiltroLib(null));
  // «Esc ✕», al final del campo: vacía lo escrito y quita el sello del formato.
  $("borrar-filtro").addEventListener("click", () => {
    buscar.value = "";
    literales.clear();
    if (window.formatoLib()) window.ponerFormatoLib(null);
    buscar.dispatchEvent(new Event("input", { bubbles: true }));
    window.terminarBusqueda();   // el foco vuelve a donde estabas antes de buscar (consola.js)
  });

  // ---------- el orden, como texto en el visor: el elegido sale en negativo con su flecha ----------
  function pintarOrden() {
    for (const b of document.querySelectorAll(".sup .ord[data-orden]")) {
      const on = b.dataset.orden === ordenLib.por;
      b.setAttribute("aria-pressed", String(on));
      const dir = on ? (ordenLib.asc ? "↑" : "↓") : "", d = b.querySelector(".dir");
      if (d && d.textContent !== dir) d.textContent = dir;
    }
  }
  document.querySelector(".sup .orden").addEventListener("click", (e) => {
    const b = e.target.closest(".ord[data-orden]");
    if (!b) return;
    e.preventDefault(); // que el foco no salte al filtro
    ponerOrdenLib(b.dataset.orden);
    pintarOrden();
  });
  pintarOrden();

  // ---------- el sello del formato en el campo: al escribir un formato seguido de espacio (o Intro, o al salir del
  // campo) la palabra se vuelve el sello del disco («FLAC», «DSD64»…) delante de lo escrito, para que se vea que filtra
  // aparte: «flac muse» busca «muse» solo en FLAC. Es el mismo filtro que la tecla Formato. Retroceso al principio del
  // campo lo devuelve a texto (y esa palabra ya no se vuelve sello hasta vaciar la búsqueda); un clic en el sello lo
  // quita. Si el sello escrito y el resto no encuentran nada pero todo leído como texto sí («opus live», el grupo Opus),
  // el sello vuelve a ser texto solo. ----------
  const sello = $("buscar-formato"), selloTx = sello.querySelector(".tx");
  const literales = new Set();
  let selloEscrito = false; // el sello salió de lo escrito (no de la tecla Formato)
  function devolverATexto(fm, cursor) {
    const w = fm.toLowerCase();
    literales.add(w);
    buscar.value = w + (buscar.value ? " " + buscar.value : "");
    const pos = cursor === "fin" ? buscar.value.length : w.length;
    buscar.setSelectionRange(pos, pos);
    window.ponerFormatoLib(null);
    buscar.dispatchEvent(new Event("input", { bubbles: true }));
  }
  function selloSobra() {
    const fm = window.formatoLib();
    const palabras = normalizar(buscar.value).split(/\s+/).filter(Boolean);
    if (!fm || !selloEscrito || !palabras.length) return false;
    const prueba = pruebaFormato(fm), conTexto = (p, ws) => ws.every((w) => textoDe(p).includes(w));
    if (pistas.some((p) => prueba(p) && conTexto(p, palabras))) return false;
    return pistas.some((p) => conTexto(p, [normalizar(fm), ...palabras]));
  }
  function selloDeLoEscrito(final) {
    const v = buscar.value;
    for (const m of v.matchAll(/\S+/g)) {
      const fin = m.index + m[0].length;
      if (!final && fin === v.length) continue; // la palabra que aún se escribe
      const k = normalizar(m[0]);
      const nombre = !literales.has(k) && nombreFormatoBuscado(k);
      if (!nombre) continue;
      buscar.value = v.slice(0, m.index) + v.slice(fin).replace(/^\s/, "");
      buscar.setSelectionRange(buscar.value.length, buscar.value.length);
      selloEscrito = true;
      window.ponerFormatoLib(nombre);
      buscar.dispatchEvent(new Event("input", { bubbles: true }));
      return;
    }
  }
  buscar.addEventListener("input", () => {
    if (!buscar.value.trim() && !window.formatoLib()) literales.clear();
    if (selloSobra()) return devolverATexto(window.formatoLib(), "fin");
    selloDeLoEscrito(false);
  });
  buscar.addEventListener("change", () => selloDeLoEscrito(true));
  buscar.addEventListener("keydown", (e) => {
    if (e.key === "Enter") selloDeLoEscrito(true);
    const fm = window.formatoLib();
    if (e.key !== "Backspace" || !fm || buscar.selectionStart !== 0 || buscar.selectionEnd !== 0) return;
    e.preventDefault();
    devolverATexto(fm);
  });
  sello.addEventListener("click", (e) => {
    e.preventDefault(); // que el clic no pase al campo
    window.ponerFormatoLib(null);
    buscar.focus();
  });
  function pintarSello(fm) {
    sello.hidden = !fm;
    if (!fm || selloTx.textContent === fm) return;
    selloTx.textContent = fm;
    sello.className = `fq sello-buscar ${calidadFormato(fm)}`;
    sello.title = `Solo ${fm}. Clic o Retroceso: quitar`;
    sello.setAttribute("aria-label", `Formato: ${fm}. Quitar`);
    // se estampa cada vez que cambia
    sello.classList.remove("estampa");
    void sello.offsetWidth;
    sello.classList.add("estampa");
  }

  // ---------- la tecla Formato, junto al orden: cada pulsación filtra por el siguiente formato de la biblioteca
  // (DSD, sin pérdida, con pérdida) y, tras el último, se apaga. Encendida, en negativo con el formato. ----------
  const teclaFmt = $("btn-formato");
  function pintarFormato() {
    const fm = window.formatoLib && window.formatoLib();
    pintarSello(fm);
    if (!fm) selloTx.textContent = "";
    teclaFmt.setAttribute("aria-pressed", String(!!fm));
    const t = fm || "Formato";
    if (teclaFmt.textContent !== t) teclaFmt.textContent = t;
    const todos = formatosBiblioteca(), i = todos.indexOf(fm);
    teclaFmt.title = fm
      ? `Solo ${fm} (${i + 1} de ${todos.length}). Pulsa: ${i + 1 < todos.length ? todos[i + 1] : "todos los formatos"}`
      : todos.length ? `Filtrar por formato. Pulsa: ${todos[0]}` : "Filtrar por formato";
  }
  window.pintarFormato = pintarFormato;
  teclaFmt.addEventListener("click", (e) => {
    e.preventDefault(); // que el foco no salte al filtro
    const todos = formatosBiblioteca(), fm = window.formatoLib();
    // si el elegido ya no está en la biblioteca (se reescaneó), se empieza por el primero
    const i = fm ? todos.indexOf(fm) : -1;
    const sig = fm && i < 0 ? todos[0] : todos[i + 1];
    if (!enLib() && window.consolaVista) window.consolaVista("lib");
    selloEscrito = false;
    window.ponerFormatoLib(sig || null);
  });
  pintarFormato();

  // ---------- el menú con banda ----------
  // Dos niveles: el principal y la lista de artistas o de géneros (nivel = "artista" | "genero").
  let nivel = null;
  let vaciando = 0; // «Vaciar historial» pide un segundo clic en 3 s
  const fila = (a, texto, extra = {}) =>
    `<button class="fila${extra.radio ? " radio" : ""}${extra.sub ? " sub" : ""}" role="${extra.radio ? "menuitemradio" : "menuitem"}" data-a="${a}"` +
    `${extra.radio ? ` aria-checked="${!!extra.on}"` : ""}${extra.i != null ? ` data-i="${esc(String(extra.i))}"` : ""}${extra.sub ? ' aria-haspopup="menu"' : ""}>` +
    `<span class="n">${esc(texto)}</span>${extra.kbd != null ? `<kbd>${esc(String(extra.kbd))}</kbd>` : ""}${extra.sub ? '<span class="flecha" aria-hidden="true">►</span>' : ""}</button>`;
  const sep = '<div class="sep" role="separator"></div>';
  const NOMBRE = { artista: "Artista", genero: "Género" };
  let opciones = [];
  function pintar() {
    const f = [];
    const filtro = window.filtroLib && window.filtroLib();
    if (nivel) {
      opciones = window.opcionesFiltroLib ? window.opcionesFiltroLib(nivel) : [];
      f.push(fila("atras", "Volver"));
      f.push(sep);
      f.push(fila("todos", nivel === "artista" ? "Todos los artistas" : "Todos los géneros", { radio: true, on: !filtro || filtro.tipo !== nivel }));
      if (!opciones.length) f.push(`<div class="nada">${nivel === "genero" ? "Las etiquetas no traen género" : "No hay artistas"}</div>`);
      opciones.forEach(([n, c], i) => f.push(fila("valor", n, { radio: true, on: !!filtro && filtro.tipo === nivel && filtro.valor === n, i, kbd: c })));
      menu.innerHTML = `<div class="banda" aria-hidden="true">${NOMBRE[nivel]}</div><div class="items largo">${f.join("")}</div>`;
      return;
    }
    f.push(fila("alb", "Álbumes", { radio: true, on: $("lib-albumes").getAttribute("aria-pressed") === "true" }));
    f.push(fila("pis", "Pistas", { radio: true, on: $("lib-pistas").getAttribute("aria-pressed") === "true" }));
    f.push(sep);
    f.push(fila("artista", "Artista", { sub: true, kbd: filtro && filtro.tipo === "artista" ? filtro.valor : null }));
    f.push(fila("genero", "Género", { sub: true, kbd: filtro && filtro.tipo === "genero" ? filtro.valor : null }));
    f.push(sep);
    // el historial y las listas: pulsar el que está abierto lo cierra y se vuelve a ver toda la biblioteca
    const hist = !!(listaActual && listaActual.historial);
    f.push(fila("historial", "Historial", { radio: true, on: hist }));
    if (hist) f.push(fila("vaciar", vaciando ? "Pulsa otra vez para vaciarlo" : "Vaciar historial"));
    [...sel.options].forEach((o, i) => { if (i > 0) f.push(fila("lista", o.textContent, { radio: true, on: i === sel.selectedIndex, i })); });
    f.push(fila("nueva", "Nueva lista…"));
    if (!$("btn-lista-renombrar").hidden) f.push(fila("renombrar", "Renombrar esta lista…"));
    if (!$("btn-lista-borrar").hidden) f.push(fila("borrar", $("btn-lista-borrar").classList.contains("confirmar") ? "Pulsa otra vez para borrarla" : "Borrar esta lista"));
    f.push(sep, fila("revisar", "Revisar álbumes…"));
    if (window.abrirDatos) f.push(fila("datos", "Canciones sin datos…"));
    if (window.abrirCalidad) f.push(fila("calidad", "Calidad real…"));
    menu.innerHTML = `<div class="banda" aria-hidden="true">Biblioteca</div><div class="items">${f.join("")}</div>`;
  }
  function repintar(conTeclado) {
    pintar();
    if (conTeclado) { const p = menu.querySelector('.fila[aria-checked="true"]') || menu.querySelector(".fila"); if (p) p.focus(); }
  }
  function abrir(conTeclado) {
    nivel = null;
    pintar();
    menu.hidden = false;
    tecla.setAttribute("aria-expanded", "true");
    if (conTeclado) { const p = menu.querySelector(".fila"); if (p) p.focus(); }
  }
  function cerrar(devolver) {
    if (menu.hidden) return;
    menu.hidden = true;
    tecla.setAttribute("aria-expanded", "false");
    if (devolver) tecla.focus();
  }
  tecla.addEventListener("click", (e) => {
    e.stopPropagation();
    if (menu.hidden) abrir(e.detail === 0);
    else cerrar();
  });
  menu.addEventListener("click", (e) => {
    e.stopPropagation();
    const b = e.target.closest(".fila");
    if (!b) return;
    const a = b.dataset.a;
    const teclado = e.detail === 0;
    if (a === "artista" || a === "genero") { nivel = a; repintar(teclado); return; }
    if (a === "atras") { const de = nivel; nivel = null; repintar(false); const v = menu.querySelector(`.fila[data-a="${de}"]`); if (v && teclado) v.focus(); return; }
    if (a === "todos" || a === "valor") {
      if (!enLib()) window.consolaVista("lib");
      window.ponerFiltroLib(a === "todos" ? null : { tipo: nivel, valor: opciones[Number(b.dataset.i)][0] });
    } else if (a === "alb") { if (!enLib()) window.consolaVista("lib"); $("lib-albumes").click(); }
    else if (a === "pis") { if (!enLib()) window.consolaVista("lib"); $("lib-pistas").click(); }
    else if (a === "historial") {
      if (!enLib()) window.consolaVista("lib");
      if (listaActual && listaActual.historial) { sel.value = ""; sel.dispatchEvent(new Event("change")); }
      else window.abrirHistorial();
    } else if (a === "vaciar") {
      if (!vaciando) {
        vaciando = setTimeout(() => { vaciando = 0; if (!menu.hidden) pintar(); }, CONFIRMAR_VACIADO_MS);
        pintar();
        const v = menu.querySelector('.fila[data-a="vaciar"]');
        if (v && teclado) v.focus();
        return;
      }
      clearTimeout(vaciando);
      vaciando = 0;
      window.vaciarHistorial();
    } else if (a === "lista") {
      if (!enLib()) window.consolaVista("lib");
      const i = Number(b.dataset.i);
      sel.selectedIndex = sel.selectedIndex === i ? 0 : i;
      sel.dispatchEvent(new Event("change"));
    } else if (a === "nueva") $("btn-lista-nueva").click();
    else if (a === "renombrar") $("btn-lista-renombrar").click();
    else if (a === "borrar") {
      // borrar pide un segundo clic: el menú se queda abierto con el aviso en la fila
      $("btn-lista-borrar").click();
      setTimeout(() => { if (!menu.hidden) pintar(); }, ACTUALIZAR_MENU_MS);
      if ($("btn-lista-borrar").classList.contains("confirmar")) return;
    } else if (a === "revisar") window.abrirRevisar();
    else if (a === "datos") window.abrirDatos();
    else if (a === "calidad") window.abrirCalidad();
    cerrar();
    pintarDonde();
  });
  document.addEventListener("click", () => cerrar());
  // teclado dentro del menú: ↑ ↓ recorren, Esc cierra
  menu.addEventListener("keydown", (e) => {
    const filas = [...menu.querySelectorAll(".fila")], i = filas.indexOf(document.activeElement);
    if (e.key === "ArrowDown") { e.preventDefault(); filas[(i + 1) % filas.length].focus(); }
    else if (e.key === "ArrowUp") { e.preventDefault(); filas[(i - 1 + filas.length) % filas.length].focus(); }
    else if (e.key === "ArrowLeft" && nivel) { e.preventDefault(); menu.querySelector('.fila[data-a="atras"]').click(); }
    else if (e.key === "ArrowRight" && document.activeElement && document.activeElement.classList.contains("sub")) { e.preventDefault(); document.activeElement.click(); }
    else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); if (nivel) menu.querySelector('.fila[data-a="atras"]').click(); else cerrar(true); }
  });

  pintarDonde();
})();
