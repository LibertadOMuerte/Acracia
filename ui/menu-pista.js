// El menú del clic derecho (tabla, pistas del álbum y rejilla): un menú con banda como el de la biblioteca
// (barra-sup.js). La banda dice qué es lo señalado y la cabecera cuál, así que cada opción solo dice qué hace.
//
// Un menú es { tipo, nombre, grupos }: grupos de opciones separados por una raya, cada opción
// { texto, accion, peligro } o { texto, submenu } (otro menú, que se abre en el sitio de este).
// Sale siempre del mismo punto de lo señalado, se pulse donde se pulse: del centro de una portada ({ centro }) o de
// debajo del título de una fila ({ bajo }).
"use strict";

(() => {
  const MARGEN_VENTANA_PX = 4; // no toca el borde de la ventana

  const menu = $("menu-pista");
  let niveles = [];      // del menú principal al que se ve
  let opciones = [];     // las del que se ve, como están en pantalla
  let volverFoco = null; // lo que tenía el foco al abrirlo

  const SEPARADOR = '<div class="sep" role="separator"></div>';
  const fila = (o, i) =>
    `<button type="button" class="fila${o.submenu ? " sub" : ""}${o.peligro ? " peligro" : ""}" role="menuitem" data-i="${i}"${o.submenu ? ' aria-haspopup="menu"' : ""}>` +
    `<span class="n">${esc(o.texto)}</span>${o.submenu ? '<span class="flecha" aria-hidden="true">►</span>' : ""}</button>`;

  function pintar() {
    const actual = niveles[niveles.length - 1];
    const dentro = niveles.length > 1;
    const grupos = [...(dentro ? [[{ texto: "Volver", accion: volver, sigue: true }]] : []), ...actual.grupos].filter((g) => g.length);
    opciones = grupos.flat();
    let i = 0;
    const partes = grupos.map((g) => g.map((o) => fila(o, i++)).join(""));
    menu.setAttribute("aria-label", dentro ? actual.tipo : `${actual.tipo}: ${actual.nombre}`);
    menu.innerHTML = `<div class="banda" aria-hidden="true">${esc(actual.tipo)}</div><div class="items">${dentro ? "" : `<div class="quien">${esc(actual.nombre)}</div>`}${partes.join(SEPARADOR)}</div>`;
  }

  // Dónde nace el menú. Una fila lo lleva debajo o, si no cabe, encima: así se sigue viendo.
  function origen({ centro, bajo }) {
    const r = (centro || bajo).getBoundingClientRect();
    if (centro) return [r.left + r.width / 2, r.top + r.height / 2];
    const cabe = r.bottom + menu.offsetHeight + MARGEN_VENTANA_PX <= innerHeight;
    return [r.left, cabe ? r.bottom : r.top - menu.offsetHeight];
  }
  // Dentro de la ventana aunque lo señalado esté cerca del borde.
  function colocar(x, y) {
    menu.style.left = `${Math.max(MARGEN_VENTANA_PX, Math.min(x, innerWidth - menu.offsetWidth - MARGEN_VENTANA_PX))}px`;
    menu.style.top = `${Math.max(MARGEN_VENTANA_PX, Math.min(y, innerHeight - menu.offsetHeight - MARGEN_VENTANA_PX))}px`;
  }

  function cambiarNivel(teclado) {
    const { left, top } = menu.getBoundingClientRect();
    pintar();
    colocar(left, top);
    (teclado ? menu.querySelector(".fila") : menu).focus({ preventScroll: true });
  }
  function volver(teclado) {
    const de = niveles.pop();
    cambiarNivel(teclado);
    if (teclado) menu.querySelectorAll(".fila")[opciones.findIndex((o) => o.submenu === de)]?.focus();
  }

  function cerrar() {
    if (menu.hidden) return;
    const conFoco = menu.contains(document.activeElement);
    menu.hidden = true;
    if (conFoco && volverFoco && volverFoco.isConnected) volverFoco.focus({ preventScroll: true });
    volverFoco = null;
  }
  window.cerrarMenuPista = cerrar;

  window.abrirMenuPista = (ancla, contenido) => {
    if (menu.hidden) volverFoco = document.activeElement;
    niveles = [contenido];
    menu.style.minWidth = "";
    pintar();
    menu.hidden = false;
    menu.style.minWidth = `${menu.offsetWidth}px`; // al entrar en otro nivel no se estrecha
    colocar(...origen(ancla));
    menu.focus({ preventScroll: true });
  };

  menu.addEventListener("click", (e) => {
    const b = e.target.closest(".fila");
    if (!b) return;
    e.stopPropagation(); // la fila puede dejar de existir: que no cuente como un clic fuera
    const o = opciones[Number(b.dataset.i)], teclado = e.detail === 0;
    if (o.submenu) {
      niveles.push(o.submenu);
      cambiarNivel(teclado);
    } else if (o.sigue) {
      o.accion(teclado);
    } else {
      cerrar();
      o.accion();
    }
  });
  // ↑ ↓ recorren, → entra, ← vuelve y Esc cierra
  menu.addEventListener("keydown", (e) => {
    const filas = [...menu.querySelectorAll(".fila")], i = filas.indexOf(document.activeElement);
    const teclas = {
      ArrowDown: () => filas[(i + 1) % filas.length].focus(),
      ArrowUp: () => filas[(Math.max(i, 0) - 1 + filas.length) % filas.length].focus(),
      ArrowRight: () => { if (i >= 0 && opciones[i].submenu) filas[i].click(); },
      ArrowLeft: () => { if (niveles.length > 1) volver(true); },
      Escape: cerrar,
    };
    if (!teclas[e.key]) return;
    e.preventDefault();
    e.stopPropagation(); // que las flechas no muevan la canción
    teclas[e.key]();
  });
  document.addEventListener("click", (e) => { if (!menu.contains(e.target)) cerrar(); });
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || menu.hidden) return;
    e.preventDefault();
    cerrar();
  });
})();
