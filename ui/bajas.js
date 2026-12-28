// Quitar canciones de la biblioteca (los archivos no se tocan; se recuperan en Opciones › Biblioteca) y eliminarlas del
// PC (a la Papelera, siempre con confirmación). Rust: comandos/bajas.rs.
"use strict";

(() => {
  const canciones = (n) => `${n} ${n === 1 ? "canción" : "canciones"}`;

  async function trasBaja(aviso) {
    await cargarPistas();
    window.dejarAlbumVacio?.();
    avisar(aviso);
  }

  async function quitar(ids) {
    try {
      await invoke("biblioteca_quitar", { ids });
      await trasBaja(ids.length === 1 ? "Quitada. Se recupera en Opciones." : `${canciones(ids.length)} fuera de la biblioteca. Se recuperan en Opciones.`);
    } catch (e) {
      avisar(String(e));
    }
  }

  // ---------- eliminar del PC ----------

  const dialogo = $("dialogo-eliminar");
  // Resuelve true si se confirma. Cancelar lleva el foco: Intro sin mirar no borra nada.
  function confirmar(que, nota, accion) {
    if (dialogo.open) return Promise.resolve(false);
    $("eliminar-que").textContent = que;
    $("eliminar-nota").textContent = nota;
    $("eliminar-si").querySelector(".t").textContent = accion;
    return new Promise((resolver) => {
      let si = false;
      $("eliminar-si").onclick = () => { si = true; dialogo.close(); };
      $("eliminar-cancelar").onclick = () => dialogo.close();
      dialogo.onclose = () => resolver(si);
      dialogo.showModal();
      $("eliminar-cancelar").focus();
    });
  }

  function notaDe({ rutas, carpetas, disco_entero, otra_copia }) {
    const n = rutas.length;
    const partes = [
      disco_entero ? `El SACD es un solo archivo: se va entero, ${canciones(n)}.` : `${canciones(n)}${carpetas ? ` y su${carpetas > 1 ? "s" : ""} carpeta${carpetas > 1 ? "s" : ""}` : ""}, a la Papelera.`,
      otra_copia ? "Te queda otra copia en la biblioteca." : "",
    ];
    return partes.filter(Boolean).join(" ");
  }

  async function eliminar(ids, nombre) {
    try {
      const previa = await invoke("eliminar_preparar", { ids });
      if (!(await confirmar(`¿Eliminar ${nombre} del PC?`, notaDe(previa), "A la Papelera"))) return;
      avisar("Eliminando…");
      let r = await invoke("eliminar", { rutas: previa.rutas, definitivo: false });
      let hechas = r.canciones, errores = r.errores, destino = "en la Papelera";
      if (r.sin_papelera.length) {
        const n = r.sin_papelera.length;
        if (await confirmar(`Se ${n === 1 ? "borrará" : "borrarán"} para siempre.`, `Esta unidad no tiene Papelera. ${canciones(n)}.`, "Borrar para siempre")) {
          r = await invoke("eliminar", { rutas: r.sin_papelera, definitivo: true });
          if (!hechas) destino = `borrada${n === 1 ? "" : "s"} para siempre`;
          hechas += r.canciones;
          errores = errores.concat(r.errores);
        }
      }
      if (errores.length) console.warn(errores);
      const fallo = errores.length ? `No se ${errores.length === 1 ? "pudo eliminar 1 archivo" : `pudieron eliminar ${errores.length} archivos`}. ¿En uso?` : "";
      const hecho = hechas ? `${canciones(hechas)} ${destino}.` : "";
      await trasBaja([hecho, fallo].filter(Boolean).join(" ") || "No se eliminó nada.");
    } catch (e) {
      avisar(String(e));
    }
  }

  // Las dos opciones del menú del clic derecho para estas pistas. `nombre`: cómo se llaman en la pregunta;
  // `que`: «canción», «canciones» o «álbum».
  window.opcionesBaja = (ids, nombre, que) => [
    { texto: `Quitar ${que === "álbum" ? "el álbum " : ""}de la biblioteca`, accion: () => quitar(ids) },
    { texto: `Eliminar ${que === "álbum" ? "el álbum " : ""}del PC…`, peligro: true, accion: () => eliminar(ids, nombre) },
  ];

  // ---------- Opciones › Biblioteca › Quitadas ----------

  let quitadas = [];
  async function pintarQuitadas() {
    quitadas = await invoke("biblioteca_quitadas");
    $("quitadas").hidden = !quitadas.length;
    $("lista-quitadas").innerHTML = quitadas
      .map((q, i) => {
        const que = q.titulo ? `${q.titulo} · ${q.album}` : `${q.album} · ${canciones(q.canciones)}`;
        return `<li><span>${esc(que)}<small>${esc(q.artista)}</small></span><button class="it quiet" type="button" data-i="${i}">Recuperar</button></li>`;
      })
      .join("");
  }
  $("btn-opciones").addEventListener("click", () => pintarQuitadas().catch((e) => avisar(String(e))));
  $("lista-quitadas").addEventListener("click", async (e) => {
    const b = e.target.closest("button[data-i]");
    if (!b) return;
    const q = quitadas[Number(b.dataset.i)];
    b.disabled = true;
    try {
      const r = await invoke("biblioteca_recuperar", { artista: q.artista, album: q.album });
      await cargarPistas();
      avisar(r.nuevas ? `${canciones(r.nuevas)} de vuelta` : "El archivo ya no está en su sitio");
    } catch (error) {
      avisar(String(error));
    }
    await pintarQuitadas();
  });
})();
