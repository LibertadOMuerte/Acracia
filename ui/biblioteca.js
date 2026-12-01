// Biblioteca: listas de reproducción y carátulas de los álbumes.
// Esqueleto mínimo, sin diseño: la búsqueda y la tabla están en app.js
// (dibujarTabla), que muestra la biblioteca entera o `listaActual`.
"use strict";

let listas = []; // [{id, nombre, pistas}] (pistas = cuántas hay)

// ---------- Selector de vista: biblioteca o una lista ----------

async function cargarListas() {
  listas = await invoke("listas");
  const sel = $("vista");
  sel.innerHTML =
    `<option value="">Toda la biblioteca</option>` +
    listas.map((l) => `<option value="${l.id}">${esc(l.nombre)} (${l.pistas})</option>`).join("");
  sel.value = listaActual ? String(listaActual.id) : "";
  // Si la lista abierta se borró, se vuelve a la biblioteca.
  if (listaActual && sel.value === "") abrirLista(null);
  $("btn-lista-renombrar").hidden = $("btn-lista-borrar").hidden = !listaActual;
}

async function abrirLista(id) {
  if (id == null) {
    listaActual = null;
  } else {
    const l = listas.find((x) => x.id === id);
    listaActual = { id, nombre: l ? l.nombre : "", pistas: await invoke("lista_pistas", { id }) };
  }
  $("btn-lista-renombrar").hidden = $("btn-lista-borrar").hidden = !listaActual;
  // Una lista se ve como lista de pistas (consola.js).
  if (listaActual && window.consolaVerPistas) window.consolaVerPistas();
  dibujarTabla();
}

// app.js la llama tras reescanear.
window.recargarLista = async () => {
  if (listaActual) listaActual.pistas = await invoke("lista_pistas", { id: listaActual.id });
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
    const id = await invoke("lista_crear", { nombre });
    if (ids.length) await invoke("lista_agregar", { id, pistas: ids });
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
  if (!listaActual) return;
  const nombre = await pedirNombre("Renombrar lista", listaActual.nombre);
  if (!nombre) return;
  try {
    await invoke("lista_renombrar", { id: listaActual.id, nombre });
    listaActual.nombre = nombre;
    await cargarListas();
  } catch (e) {
    avisar(String(e));
  }
});

// Borrar pide un segundo clic en 3 s en vez de un diálogo de confirmación.
$("btn-lista-borrar").addEventListener("click", async (e) => {
  const b = e.currentTarget;
  if (!listaActual) return;
  if (!b.classList.contains("confirmar")) {
    b.classList.add("confirmar");
    b.title = "Pulsa otra vez para borrar la lista";
    avisar(`Pulsa otra vez para borrar «${listaActual.nombre}»`);
    setTimeout(() => b.classList.remove("confirmar"), 3000);
    return;
  }
  b.classList.remove("confirmar");
  await invoke("lista_borrar", { id: listaActual.id });
  listaActual = null;
  await cargarListas();
  dibujarTabla();
});

// ---------- Menú del clic derecho en una pista ----------

function filasElegidas(tr) {
  // Si se pulsa sobre una de las elegidas, cuentan todas; si no, solo esa.
  if (!tr.classList.contains("elegida")) {
    for (const x of $("pistas").querySelectorAll("tr.elegida")) x.classList.remove("elegida");
    tr.classList.add("elegida");
  }
  return [...$("pistas").querySelectorAll("tr.elegida")];
}

function cerrarMenu() {
  $("menu-pista").hidden = true;
}

$("pistas").addEventListener("contextmenu", (e) => {
  const tr = e.target.closest("tr.pista");
  if (!tr) return;
  e.preventDefault();
  const filas = filasElegidas(tr);
  const ids = filas.map((f) => Number(f.dataset.id));
  const entradas = filas.map((f) => Number(f.dataset.entrada)).filter((x) => !isNaN(x));
  const m = $("menu-pista");
  const opciones = [];
  if (listaActual && entradas.length) {
    opciones.push({ texto: `Quitar de «${listaActual.nombre}»`, accion: () => quitar(entradas) });
  }
  for (const l of listas) {
    if (listaActual && l.id === listaActual.id) continue;
    opciones.push({ texto: `Añadir a «${l.nombre}»`, accion: () => agregar(l, ids) });
  }
  opciones.push({ texto: "Añadir a una lista nueva…", accion: () => nuevaLista(ids) });
  m.innerHTML = opciones.map((o, i) => `<button data-i="${i}">${esc(o.texto)}</button>`).join("");
  m.onclick = (ev) => {
    const b = ev.target.closest("button[data-i]");
    if (!b) return;
    cerrarMenu();
    opciones[Number(b.dataset.i)].accion();
  };
  m.hidden = false;
  // Dentro de la ventana aunque se pulse cerca del borde.
  m.style.left = `${Math.min(e.clientX, innerWidth - m.offsetWidth - 4)}px`;
  m.style.top = `${Math.min(e.clientY, innerHeight - m.offsetHeight - 4)}px`;
});

document.addEventListener("click", (e) => {
  if (!e.target.closest("#menu-pista")) cerrarMenu();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") cerrarMenu();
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

async function quitar(entradas) {
  for (const entrada of entradas) await invoke("lista_quitar", { entrada });
  await window.recargarLista();
  await cargarListas();
  dibujarTabla();
}

// ---------- Carátulas de los álbumes ----------

// Se piden solo las cabeceras de álbum que se ven, una vez por álbum.
const caratulas = new Map(); // clave del álbum -> promesa de la URL data: (o null)
const observador = new IntersectionObserver(
  (entradas) => {
    for (const e of entradas) {
      if (!e.isIntersecting) continue;
      observador.unobserve(e.target);
      ponerCaratula(e.target);
    }
  },
  { root: $("pistas").closest(".biblioteca"), rootMargin: "300px" }
);

// Carátula de un álbum (URL data: o null), pedida una sola vez. También la
// usa la rejilla de álbumes (consola.js).
function caratula(clave, id) {
  if (!caratulas.has(clave)) caratulas.set(clave, invoke("portada", { id: Number(id) }).catch(() => null));
  return caratulas.get(clave);
}
window.caratulaAlbum = caratula;

async function ponerCaratula(img) {
  const url = await caratula(img.dataset.clave, img.dataset.id);
  if (url) img.src = url;
  else img.classList.add("sin");
}

// app.js la llama cada vez que redibuja la tabla.
window.cargarMiniPortadas = () => {
  observador.disconnect();
  for (const img of $("pistas").querySelectorAll("img.mini-portada")) observador.observe(img);
};

cargarListas().catch((e) => avisar(String(e)));
window.cargarMiniPortadas(); // por si la tabla se dibujó antes de cargar este archivo
