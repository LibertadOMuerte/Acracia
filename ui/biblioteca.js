// Biblioteca: listas de reproducción (las portadas están en portadas.js).
// La búsqueda y la tabla están en app.js
// (dibujarTabla), que muestra la biblioteca entera o `listaActual`.
"use strict";

const CONFIRMAR_BORRADO_MS = 3000;
const MARGEN_MENU_VENTANA_PX = 4; // el menú de una pista no toca el borde de la ventana

let listas = []; // [{id, nombre, pistas}] (pistas = cuántas hay)

// ---------- Selector de vista: biblioteca o una lista ----------

let apertura = 0, recarga = 0;
let confirmacion = null, finConfirmacion = 0;
const botonBorrar = $("btn-lista-borrar");
const tituloBorrar = botonBorrar.title;

function cancelarBorrado() {
  clearTimeout(finConfirmacion);
  confirmacion = null;
  botonBorrar.classList.remove("confirmar");
  botonBorrar.title = tituloBorrar;
}

function actualizarAccionesLista() {
  const editable = listaActual && !listaActual.historial;
  $("btn-lista-renombrar").hidden = botonBorrar.hidden = !editable;
}

async function cargarListas() {
  listas = await invoke("listas");
  const sel = $("vista");
  sel.innerHTML =
    `<option value="">Toda la biblioteca</option>` +
    listas.map((l) => `<option value="${l.id}">${esc(l.nombre)} (${l.pistas})</option>`).join("");
  sel.value = listaActual && !listaActual.historial ? String(listaActual.id) : "";
  // Si la lista abierta se borró, se vuelve a la biblioteca.
  if (listaActual && !listaActual.historial && sel.value === "") abrirLista(null);
  actualizarAccionesLista();
}

// La última elección manda aunque una consulta anterior tarde más en volver.
async function mostrarLista(destino) {
  const turno = ++apertura;
  cancelarBorrado();
  if (destino) {
    try {
      destino.pistas = await leerLista(destino);
    } catch (error) {
      if (turno === apertura) {
        $("vista").value = listaActual && !listaActual.historial ? String(listaActual.id) : "";
        avisar(String(error));
      }
      return;
    }
  }
  if (turno !== apertura) return;
  listaActual = destino;
  $("vista").value = destino && !destino.historial ? String(destino.id) : "";
  actualizarAccionesLista();
  if (destino) window.consolaVerPistas?.();
  dibujarTabla();
  window.pintarDonde?.();
}

function abrirLista(id) {
  if (id == null) return mostrarLista(null);
  const lista = listas.find((x) => x.id === id);
  return mostrarLista({ id, nombre: lista?.nombre || "" });
}

function leerLista(lista) {
  return lista.historial ? invoke("historial") : invoke("lista_pistas", { id: lista.id });
}

// Una recarga del historial o del escaneo no puede sustituir una lista recién abierta.
window.recargarLista = async () => {
  const lista = listaActual;
  if (!lista) return false;
  const turno = ++recarga;
  const pistas = await leerLista(lista);
  if (turno !== recarga || lista !== listaActual) return false;
  lista.pistas = pistas;
  return true;
};

window.abrirHistorial = () => mostrarLista({ id: "historial", nombre: "Historial", historial: true });
window.recargarHistorial = async () => {
  if (listaActual?.historial && await window.recargarLista().catch(() => false)) dibujarTabla();
};
window.vaciarHistorial = async () => {
  await invoke("historial_vaciar");
  await window.recargarHistorial();
  avisar("Historial vacío");
};

$("vista").addEventListener("change", (e) => abrirLista(e.target.value ? Number(e.target.value) : null));

// ---------- Nombre de una lista (nueva o renombrar) ----------

function pedirNombre(titulo, valor = "") {
  return new Promise((resolver) => {
    const d = $("dialogo-lista");
    $("lista-titulo").textContent = titulo;
    $("lista-nombre").value = valor;
    d.returnValue = "";
    d.onclose = () => resolver(d.returnValue === "ok" ? $("lista-nombre").value.trim() : null);
    d.showModal();
    $("lista-nombre").select();
  });
}

async function nuevaLista(ids = []) {
  const nombre = await pedirNombre("Nueva lista");
  if (!nombre) return;
  try {
    const id = await invoke("lista_crear", { nombre, pistas: ids });
    await cargarListas();
    if (!ids.length) {
      $("vista").value = String(id);
      await abrirLista(id);
    } else {
      avisar(`${ids.length === 1 ? "Pista añadida" : `${ids.length} pistas añadidas`} a «${nombre}»`);
    }
  } catch (e) {
    avisar(String(e));
  }
}

$("btn-lista-nueva").addEventListener("click", () => nuevaLista());

$("btn-lista-renombrar").addEventListener("click", async () => {
  const lista = listaActual;
  if (!lista || lista.historial) return;
  const nombre = await pedirNombre("Renombrar lista", lista.nombre);
  if (!nombre || lista !== listaActual) return;
  try {
    await invoke("lista_renombrar", { id: lista.id, nombre });
    if (listaActual?.id === lista.id) listaActual.nombre = nombre;
    await cargarListas();
  } catch (e) {
    avisar(String(e));
  }
});

// La confirmación pertenece a la lista que se nombró en el aviso.
botonBorrar.addEventListener("click", async () => {
  const lista = listaActual;
  if (!lista || lista.historial) return;
  if (confirmacion !== lista) {
    cancelarBorrado();
    confirmacion = lista;
    botonBorrar.classList.add("confirmar");
    botonBorrar.title = "Pulsa otra vez para borrar la lista";
    avisar(`Pulsa otra vez para borrar «${lista.nombre}»`);
    finConfirmacion = setTimeout(cancelarBorrado, CONFIRMAR_BORRADO_MS);
    return;
  }
  cancelarBorrado();
  try {
    await invoke("lista_borrar", { id: lista.id });
    if (listaActual === lista) {
      listaActual = null;
      actualizarAccionesLista();
      dibujarTabla();
    }
    await cargarListas();
  } catch (error) {
    avisar(String(error));
  }
});

// ---------- Menú del clic derecho en una pista ----------

function cerrarMenu() {
  $("menu-pista").hidden = true;
}

$("pistas").addEventListener("contextmenu", (e) => {
  const tr = e.target.closest("tr.pista");
  if (!tr) return;
  e.preventDefault();
  const indice = Number(tr.dataset.i);
  if (!elegidas.has(indice)) elegirPista(indice);
  const seleccion = posicionesElegidas().map(i => visibles[i]);
  const ids = seleccion.map(p => p.id);
  const entradas = seleccion.filter(p => p.entrada != null).map(p => p.entrada);
  const opciones = [];
  if (listaActual && listaActual.historial && entradas.length) {
    opciones.push({ texto: "Quitar del historial", accion: () => quitarDelHistorial(entradas) });
  } else if (listaActual && entradas.length) {
    const lista = listaActual;
    opciones.push({ texto: `Quitar de «${lista.nombre}»`, accion: () => quitar(lista, entradas) });
  }
  for (const l of listas) {
    if (listaActual && l.id === listaActual.id) continue;
    opciones.push({ texto: `Añadir a «${l.nombre}»`, accion: () => agregar(l, ids) });
  }
  opciones.push({ texto: "Añadir a una lista nueva…", accion: () => nuevaLista(ids) });
  if (window.abrirDatos) opciones.push({ texto: ids.length === 1 ? "Buscar datos de la canción…" : `Buscar datos de ${ids.length} canciones…`, accion: () => window.abrirDatos(ids) });
  abrirMenuPista(e, opciones);
});

// El menú del clic derecho con estas opciones ({ texto, accion }), junto al puntero (también lo usa la vista del álbum).
function abrirMenuPista(e, opciones) {
  const m = $("menu-pista");
  m.innerHTML = opciones.map((o, i) => `<button data-i="${i}">${esc(o.texto)}</button>`).join("");
  m.onclick = (ev) => {
    const b = ev.target.closest("button[data-i]");
    if (!b) return;
    cerrarMenu();
    opciones[Number(b.dataset.i)].accion();
  };
  m.hidden = false;
  // Dentro de la ventana aunque se pulse cerca del borde.
  m.style.left = `${Math.min(e.clientX, innerWidth - m.offsetWidth - MARGEN_MENU_VENTANA_PX)}px`;
  m.style.top = `${Math.min(e.clientY, innerHeight - m.offsetHeight - MARGEN_MENU_VENTANA_PX)}px`;
}
window.abrirMenuPista = abrirMenuPista;

document.addEventListener("click", (e) => {
  if (!e.target.closest("#menu-pista")) cerrarMenu();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("menu-pista").hidden) {
    e.preventDefault();
    cerrarMenu();
  }
});
$("pistas").closest(".biblioteca").addEventListener("scroll", cerrarMenu);

async function agregar(lista, ids) {
  try {
    await invoke("lista_agregar", { id: lista.id, pistas: ids });
    avisar(`${ids.length === 1 ? "Pista añadida" : `${ids.length} pistas añadidas`} a «${lista.nombre}»`);
    await cargarListas();
  } catch (e) {
    avisar(String(e));
  }
}

async function quitarDelHistorial(entradas) {
  await invoke("historial_quitar", { entradas });
  await window.recargarHistorial();
}

async function quitar(lista, entradas) {
  if (lista !== listaActual) return;
  try {
    await invoke("lista_quitar", { id: lista.id, entradas });
    if (lista === listaActual && await window.recargarLista()) dibujarTabla();
    await cargarListas();
  } catch (error) {
    avisar(String(error));
  }
}

cargarListas().catch((e) => avisar(String(e)));
