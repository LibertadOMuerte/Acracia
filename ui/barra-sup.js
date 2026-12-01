// Barra superior (B2): una tecla «Biblioteca ▾» que abre el menú con banda (vista, artista ›, género ›, listas) y una
// LCD que dice dónde estás y donde se escribe el filtro. El menú no hace nada por su cuenta: pulsa los mandos de siempre, que siguen en la página ocultos
// (#btn-vista, #lib-albumes, #lib-pistas, #vista, #btn-lista-*, #btn-upnp), así que consola.js y biblioteca.js no cambian.
"use strict";

(function () {
  const tecla = $("btn-biblioteca"), menu = $("menu-biblioteca"), donde = $("sup-donde"), buscar = $("buscar");
  const sleeve = $("sleeve"), sel = $("vista"), cuenta = $("lib-cuenta");
  const enLib = () => sleeve.dataset.view === "lib";

  // ---------- la LCD: dónde estás ----------
  function pintarDonde() {
    const partes = [];
    if (sel.selectedIndex > 0) partes.push(sel.options[sel.selectedIndex].textContent);
    const f = window.filtroLib && window.filtroLib();
    if (f) partes.push(f.valor);
    if (!partes.length) partes.push("Toda la biblioteca");
    if (cuenta.textContent) partes.push(cuenta.textContent);
    const t = partes.join(" · ");
    if (donde.textContent !== t) donde.textContent = t;
  }
  window.pintarDonde = pintarDonde;
  new MutationObserver(pintarDonde).observe(cuenta, { childList: true, characterData: true, subtree: true });
  new MutationObserver(pintarDonde).observe(sel, { childList: true, subtree: true, attributes: true });
  sel.addEventListener("change", pintarDonde);
  // Escribir en la LCD desde la reproducción lleva a la biblioteca.
  buscar.addEventListener("focus", () => { if (!enLib() && window.consolaVista) window.consolaVista("lib"); });

  // ---------- el orden, dentro de la LCD: el elegido sale en negativo con su flecha ----------
  function pintarOrden() {
    for (const b of document.querySelectorAll(".sup .ord")) {
      const on = b.dataset.orden === ordenLib.por;
      b.setAttribute("aria-pressed", String(on));
      b.dataset.dir = on ? (ordenLib.asc ? "↑" : "↓") : "";
    }
  }
  document.querySelector(".sup .orden").addEventListener("click", (e) => {
    const b = e.target.closest(".ord");
    if (!b) return;
    e.preventDefault(); // dentro de la LCD (un label): que no salte al filtro
    ponerOrdenLib(b.dataset.orden);
    pintarOrden();
  });
  pintarOrden();

  // ---------- el menú con banda ----------
  // Dos niveles: el principal y la lista de artistas o de géneros (nivel = "artista" | "genero").
  let nivel = null;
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
    // las listas: pulsar la que está abierta la cierra y se vuelve a ver toda la biblioteca
    [...sel.options].forEach((o, i) => { if (i > 0) f.push(fila("lista", o.textContent, { radio: true, on: i === sel.selectedIndex, i })); });
    f.push(fila("nueva", "Nueva lista…"));
    if (!$("btn-lista-renombrar").hidden) f.push(fila("renombrar", "Renombrar esta lista…"));
    if (!$("btn-lista-borrar").hidden) f.push(fila("borrar", $("btn-lista-borrar").classList.contains("confirmar") ? "Pulsa otra vez para borrarla" : "Borrar esta lista"));
    f.push(sep, fila("revisar", "Revisar álbumes…"));
    if ($("btn-upnp")) f.push(fila("upnp", "Recibir por UPnP…"));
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
    else if (a === "lista") {
      if (!enLib()) window.consolaVista("lib");
      const i = Number(b.dataset.i);
      sel.selectedIndex = sel.selectedIndex === i ? 0 : i;
      sel.dispatchEvent(new Event("change"));
    } else if (a === "nueva") $("btn-lista-nueva").click();
    else if (a === "renombrar") $("btn-lista-renombrar").click();
    else if (a === "borrar") {
      // borrar pide un segundo clic: el menú se queda abierto con el aviso en la fila
      $("btn-lista-borrar").click();
      setTimeout(() => { if (!menu.hidden) pintar(); }, 50);
      if ($("btn-lista-borrar").classList.contains("confirmar")) return;
    } else if (a === "upnp") $("btn-upnp").click();
    else if (a === "revisar") window.abrirRevisar();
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
