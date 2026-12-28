// Biblioteca: listas de reproducción (las portadas están en portadas.js).
// La búsqueda y la tabla están en app.js
// (dibujarTabla), que muestra la biblioteca entera o `listaActual`.
"use strict";

const CONFIRMAR_BORRADO_MS = 3000;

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

// ---------- Menú del clic derecho en una pista (menu-pista.js) ----------

$("pistas").addEventListener("contextmenu", (e) => {
  const tr = e.target.closest("tr.pista");
  if (!tr) return;
  e.preventDefault();
  const indice = Number(tr.dataset.i);
  if (!elegidas.has(indice)) elegirPista(indice);
  const seleccion = posicionesElegidas().map(i => visibles[i]);
  const ids = seleccion.map(p => p.id);
  const entradas = seleccion.filter(p => p.entrada != null).map(p => p.entrada);
  const una = seleccion.length === 1;
  const { ver, herramientas, bajas } = window.opcionesDe({ ids, nombre: una ? `«${seleccion[0].titulo}»` : `${ids.length} canciones`, que: una ? "canción" : "canciones" });
  if (una && window.verAlbumDePista) ver.unshift({ texto: "Ver el álbum", accion: () => window.verAlbumDePista(ids[0], tr.getBoundingClientRect()) });
  if (listaActual && entradas.length) {
    const lista = listaActual;
    bajas.unshift(lista.historial
      ? { texto: "Quitar del historial", accion: () => quitarDelHistorial(entradas) }
      : { texto: `Quitar de «${lista.nombre}»`, accion: () => quitar(lista, entradas) });
  }
  window.abrirMenuPista({ bajo: tr.querySelector(".t") || tr.cells[1] }, { // el título, en las dos formas de la fila (app.js)
    tipo: una ? "Canción" : "Canciones",
    nombre: una ? seleccion[0].titulo : `${ids.length} elegidas`,
    grupos: [una ? ver : [], [anadirALista(ids)], herramientas, bajas],
  });
});

// «Añadir a una lista»: las que hay (menos la que se ve) y una nueva.
function anadirALista(ids) {
  const otras = listas.filter((l) => !listaActual || l.id !== listaActual.id);
  const nueva = () => nuevaLista(ids);
  if (!otras.length) return { texto: "Añadir a una lista nueva…", accion: nueva };
  return { texto: "Añadir a una lista", submenu: { tipo: "Listas", grupos: [
    otras.map((l) => ({ texto: l.nombre, accion: () => agregar(l, ids) })),
    [{ texto: "Lista nueva…", accion: nueva }],
  ] } };
}

// Lo que se puede hacer con estas pistas (una canción, varias o un álbum), por tipo de herramienta. `nombre`: en la
// pregunta de eliminar; `que`: «canción», «canciones» o «álbum». Las del álbum lo dicen en cada opción, para no
// confundirlas con las de una canción.
window.opcionesDe = ({ ids, nombre, que }) => ({
  ver: window.opcionesArchivo(ids, que),
  herramientas: [
    window.abrirDatos && { texto: `Buscar metadatos${que === "álbum" ? " del álbum" : ""}…`, accion: () => window.abrirDatos(ids) },
    window.abrirCalidad && { texto: `Analizar calidad${que === "álbum" ? " del álbum" : ""}…`, accion: () => window.abrirCalidad(ids) },
  ].filter(Boolean),
  bajas: window.opcionesBaja(ids, nombre, que),
});

$("pistas").closest(".biblioteca").addEventListener("scroll", window.cerrarMenuPista);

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
