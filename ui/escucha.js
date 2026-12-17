// Menú «Perfiles de escucha» del ecualizador: cada dispositivo de salida (DAC,
// monitor, altavoces…) con su perfil, que se carga solo al elegirlo en Salida.
// Desde el 2026-12-16 se abre desde «para 🎧 ‹dispositivo›», a la derecha de la
// pieza «Perfil … para …», y sale debajo de ella. Aquí se ve
// la lista, se escribe qué auriculares van en cada una, se le pone un perfil
// guardado o se olvida.
"use strict";

(() => {
  const CAMBIO_DISPOSITIVO_MS = 400;

  const lista = $("escucha-lista");
  const activo = $("escucha-activo");
  const menu = $("peq-escucha");
  const boton = $("peq-btn-salida");
  const ICONO = '<svg class="esc-ico" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 1h6v1h1v1h1v5H9V3H8V2H4v1H3v5H1V3h1V2h1zM1 8h3v3H1zM8 8h3v3H8z"/></svg>';
  let datos = null, presets = [];
  let recien = -1; // la fila a la que se acaba de poner perfil: su desplegable lo confirma con un destello

  // La pieza dice para qué dispositivo es el perfil (o que es el mismo para todos).
  const TODOS = "todos los dispositivos";
  function pintarSalida() {
    const f = datos && datos.filas.find((x) => x.actual);
    const nombre = f ? f.salida : ($("lbl-salida") && $("lbl-salida").textContent) || "—";
    $("peq-salida-nombre").textContent = datos && !datos.activado ? TODOS : nombre;
    boton.title = f && datos.activado
      ? `Este perfil es el de ${f.salida}. Pulsa para ver qué perfil usa cada dispositivo`
      : "Perfiles de escucha: qué perfil usa cada dispositivo";
  }

  function pintar() {
    if (!datos) return;
    pintarSalida();
    activo.checked = datos.activado;
    lista.hidden = !datos.activado;
    $("peq-escucha").classList.toggle("apagada", !datos.activado);
    if (!datos.filas.length) {
      lista.innerHTML = '<li class="vacio">Elige un dispositivo en Salida y aparecerá aquí con su perfil.</li>';
      return;
    }
    lista.innerHTML = datos.filas.map((f, i) => {
      const estado = (f.actual ? '<span class="esc-uso">En uso</span>' : f.conectada ? "" : '<span class="esc-off">Sin conectar</span>')
        + (f.predeterminada ? '<span class="esc-off">Predeterminada</span>' : "");
      const perfil = !f.guardada ? "Sin perfil propio" : !f.activado ? "EQ apagada" : f.nombre || "Sin nombre";
      const win = f.con_apo === true && datos.en_windows ? "Todo Windows" : f.con_apo === false ? "Sin Equalizer APO" : "";
      // El desplegable dice el perfil que tiene la salida (si no, «Poner perfil…»); entonces no se repite debajo.
      const puesto = f.guardada && f.activado ? f.nombre || "Sin nombre" : "";
      const detalle = [presets.length && puesto ? "" : perfil, f.api, win].filter(Boolean).map(esc).join(" · ");
      const poner = presets.length ? desplegable(f, i, puesto) : "";
      const olvidar = f.actual || !f.guardada ? "" : `<button class="it" type="button" data-olvidar="${i}" title="Olvidar el perfil de este dispositivo">Olvidar</button>`;
      return `<li class="esc-fila${f.actual ? " actual" : ""}">${ICONO}
        <div class="esc-txt">
          <div class="esc-salida"><span class="nom">${esc(f.salida)}</span>${estado}</div>
          <input class="esc-auri" type="text" data-i="${i}" maxlength="80" autocomplete="off" spellcheck="false" placeholder="${f.guardada ? "Auriculares o altavoces" : "Ponle un perfil para recordarlo"}" value="${esc(f.auriculares)}" aria-label="Auriculares de ${esc(f.salida)}"${f.guardada ? "" : " disabled"}>
          <div class="esc-det">${detalle}</div>
        </div>
        <div class="esc-acc">${poner}${olvidar}</div>
      </li>`;
    }).join("");
  }

  // Desplegable de perfil de una fila: muestra el que tiene puesto. Si no es uno de los guardados (sin nombre o
  // modificado), sale como primera opción, sin poder elegirse, para que se lea igual.
  function desplegable(f, i, puesto) {
    const guardado = presets.some((p) => p.nombre === puesto);
    const primera = !puesto ? '<option value="" selected>Poner perfil…</option>'
      : guardado ? "" : `<option value="" selected disabled>${esc(puesto)}</option>`;
    const opciones = presets.map((p) => `<option value="${esc(p.nombre)}"${p.nombre === puesto ? " selected" : ""}>${esc(p.nombre)}</option>`).join("");
    const titulo = puesto ? `Perfil de este dispositivo: ${puesto}. Elige otro para cambiarlo` : "Poner a este dispositivo un perfil guardado";
    const clases = ["lcdsel", "pieza", puesto ? "puesto" : "sin-perfil", i === recien ? "recien" : ""].filter(Boolean).join(" ");
    return `<span class="${clases}" title="${esc(titulo)}"><span class="tx"><select data-i="${i}" aria-label="Perfil de ${esc(f.salida)}">${primera}${opciones}</select></span><span class="k" aria-hidden="true">▾</span></span>`;
  }

  async function cargar() {
    try {
      [datos, presets] = await Promise.all([invoke("escucha_obtener"), invoke("peq_presets").catch(() => [])]);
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

  lista.addEventListener("change", async (e) => {
    const t = e.target;
    const f = datos && datos.filas[Number(t.dataset.i)];
    if (!f) return;
    try {
      if (t.tagName === "SELECT") {
        const preset = t.value;
        if (!preset) return;
        recien = Number(t.dataset.i);
        if (f.actual) {
          // La salida en uso: por el PEQ, con el aviso de salto de volumen.
          if (window.peqCargarPreset) await window.peqCargarPreset(preset);
          await cargar();
        } else {
          datos = await invoke("escucha_asignar", { clave: f.clave, preset });
          pintar();
          avisar(`${f.salida} · ${preset}`);
        }
        recien = -1;
      } else if (t.classList.contains("esc-auri")) {
        datos = await invoke("escucha_auriculares", { clave: f.clave, texto: t.value });
        pintar();
      }
    } catch (err) {
      avisar(String(err));
      cargar();
    }
  });
  // Enter en el nombre de los auriculares: guardar.
  lista.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && e.target.classList.contains("esc-auri")) {
      e.preventDefault();
      e.target.blur();
    }
    // Al escribir, las teclas no deben llegar a los atajos del ecualizador (Supr, flechas…).
    if (e.target.tagName === "INPUT" && e.target.type === "text") e.stopPropagation();
  });

  lista.addEventListener("click", async (e) => {
    const b = e.target.closest("button[data-olvidar]");
    if (!b) return;
    const f = datos && datos.filas[Number(b.dataset.olvidar)];
    if (!f) return;
    try {
      datos = await invoke("escucha_olvidar", { clave: f.clave });
      pintar();
      avisar(`Perfil de ${f.salida} olvidado`);
    } catch (err) {
      avisar(String(err));
    }
  });

  // Abrir y cerrar el menú, como el de Perfil: uno solo abierto a la vez.
  function cerrar() { menu.hidden = true; }
  boton.addEventListener("click", (e) => {
    e.stopPropagation();
    $("peq-presets").hidden = true;
    menu.hidden = !menu.hidden;
    if (menu.hidden) return;
    cargar();
  });
  $("peq-btn-presets").addEventListener("click", cerrar);
  menu.addEventListener("click", (e) => e.stopPropagation());
  document.addEventListener("click", cerrar);
  new MutationObserver(() => boton.setAttribute("aria-expanded", String(!menu.hidden)))
    .observe(menu, { attributes: true, attributeFilter: ["hidden"] });
  // Escape con el menú abierto solo lo cierra (antes de que la consola salga del ecualizador).
  window.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || menu.hidden) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    cerrar();
    boton.focus();
  }, true);
  const salirPeq = window.peqAlSalir;
  if (salirPeq) window.peqAlSalir = (...a) => { cerrar(); return salirPeq(...a); };

  // Se lee al abrir el ecualizador y, con él abierto, al cambiar de salida.
  const siAbierto = () => { if ($("peq").offsetParent) cargar(); };
  const abrirPeq = window.peqAbrir;
  if (abrirPeq) window.peqAbrir = async (...a) => { const r = await abrirPeq(...a); cargar(); return r; };
  $("dispositivo").addEventListener("change", () => setTimeout(siAbierto, CAMBIO_DISPOSITIVO_MS));
  if (window.__TAURI__ && window.__TAURI__.event) window.__TAURI__.event.listen("peq-salida", siAbierto);
})();
