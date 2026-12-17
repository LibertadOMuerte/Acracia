// Buscador de perfiles de AutoEQ dentro del PEQ: escribe el modelo de tus
// auriculares, elige la fuente de la medida y el perfil se descarga, se
// guarda para usarlo sin conexión y se aplica (con el mismo aviso de salto
// de volumen que al importar un archivo).
//
// El mismo panel busca también solo la medida de unos auriculares (su
// respuesta en frecuencia, sin perfil) para dibujarla en la gráfica, desde
// «Respuesta de auriculares…»: modo "medida".
"use strict";

(() => {
  const MOSTRAR_ESPERA_MS = 250;
  const PAUSA_BUSQUEDA_MS = 140;

  const TIPO = { "over-ear": "Over-ear", "in-ear": "In-ear", earbud: "Earbud" };
  const boton = $("peq-autoeq");
  const panel = $("peq-autoeq-panel");
  const entrada = $("peq-autoeq-texto");
  const lista = $("peq-autoeq-lista");
  const estado = $("peq-autoeq-estado");
  const pie = $("peq-autoeq-pie");
  const PIE_PERFIL = pie.innerHTML;
  const PIE_MEDIDA =
    `<button id="peq-autoeq-archivo" class="peq-autoeq-renovar"><i class="ti ti-folder-open"></i> Abrir un archivo de medida…</button><br>` +
    "Medidas recopiladas por AutoEQ (Jaakko Pasanen, MIT); cada una es de quien la midió. Las de crinacle no se pueden publicar. " +
    "Compara solo medidas del mismo equipo (GRAS, 711…).";

  // "perfil": aplica un perfil de EQ. "medida": solo carga la medida.
  let modo = "perfil";

  let turno = 0;          // descarta respuestas de búsquedas ya superadas
  let espera = null;
  let ocupado = false;    // descargando/aplicando un perfil

  const fecha = (s) => new Date(s * MS_POR_SEGUNDO).toLocaleDateString("es-ES", { day: "numeric", month: "short", year: "numeric" });

  function pintarEstado(b, cargando) {
    if (cargando) {
      estado.className = "peq-autoeq-estado";
      estado.innerHTML = `<i class="ti ti-loader-2 gira"></i> Buscando…`;
      return;
    }
    const partes = [];
    const [uno, varios] = modo === "medida" ? ["medida guardada", "medidas guardadas"] : ["perfil guardado", "perfiles guardados"];
    if (b.total && b.fecha_indice) partes.push(`${b.total.toLocaleString("es-ES")} ${modo === "medida" ? "medidas" : "perfiles"} · índice del ${fecha(b.fecha_indice)}`);
    else if (b.total) partes.push(`${b.total} ${b.total === 1 ? uno : varios}`);
    if (b.guardados) partes.push(`${b.guardados} sin conexión`);
    let html = esc(partes.join(" · "));
    if (b.fecha_indice || b.aviso) html += `${html ? " · " : ""}<button id="peq-autoeq-renovar" class="peq-autoeq-renovar" title="Descarga de nuevo el índice de AutoEQ (se renueva solo cada 7 días)">Actualizar</button>`;
    if (b.aviso) html = `<span class="aviso"><i class="ti ti-wifi-off"></i> ${esc(b.aviso)}</span>${html ? "<br>" + html : ""}`;
    estado.className = "peq-autoeq-estado";
    estado.innerHTML = html;
  }

  function pintar(b, texto) {
    pintarEstado(b, false);
    const vacio = !texto.trim();
    if (!b.modelos.length) {
      lista.innerHTML = vacio
        ? `<li class="vacio">Escribe la marca o el modelo, por ejemplo «HD 650», «HD650» o «Truthear Zero».</li>`
        : `<li class="vacio">Ningún modelo coincide con «${esc(texto.trim())}».</li>`;
      return;
    }
    const cabecera = vacio ? `<li class="titulo">${modo === "medida" ? "Medidas guardadas" : "Guardados"} (funcionan sin conexión)</li>` : "";
    lista.innerHTML =
      cabecera +
      b.modelos
        .map((m) => {
          const fuentes = m.fuentes
            .map((f, i) => {
              const recomendada = i === 0 && m.fuentes.length > 1 && !vacio;
              const titulo =
                `Medido por ${f.fuente}${f.equipo ? " con " + f.equipo : ""}.` +
                (recomendada
                  ? modo === "medida"
                    ? " Fuente recomendada para este modelo (AutoEQ prefiere oratory1990, después Rtings)."
                    : " Fuente recomendada para este modelo (AutoEQ prefiere oratory1990, después crinacle)."
                  : "") +
                (modo === "medida"
                  ? f.guardado ? " Guardada: se carga sin conexión." : " Se descarga de GitHub y queda guardada."
                  : f.guardado ? " Guardado: se aplica sin conexión." : " Se descarga de GitHub y queda guardado.");
              return (
                `<button class="peq-autoeq-fuente${recomendada ? " recomendada" : ""}" data-ruta="${esc(f.ruta)}" title="${esc(titulo)}">` +
                (recomendada ? `<i class="ti ti-star"></i>` : "") +
                `${esc(f.fuente)}${f.equipo ? ` <small>${esc(f.equipo)}</small>` : ""}` +
                (f.guardado ? ` <i class="ti ti-device-floppy guardado"></i>` : "") +
                `</button>`
              );
            })
            .join("");
          return (
            `<li class="peq-autoeq-modelo"><div class="nombre"><span>${esc(m.modelo)}</span>` +
            (m.tipo ? `<span class="tipo">${esc(TIPO[m.tipo] || m.tipo)}</span>` : "") +
            `</div><div class="fuentes">${fuentes}</div></li>`
          );
        })
        .join("") +
      (b.mas ? `<li class="vacio">Hay más coincidencias: escribe más del nombre para afinar.</li>` : "");
  }

  async function buscar(renovar) {
    const texto = entrada.value;
    const yo = ++turno;
    // Solo se ve «Buscando…» si tarda (la primera vez descarga el índice).
    const lento = setTimeout(() => yo === turno && pintarEstado(null, true), MOSTRAR_ESPERA_MS);
    try {
      const b = await invoke("autoeq_buscar", { texto, renovar: !!renovar, medidas: modo === "medida" });
      if (yo !== turno) return;
      pintar(b, texto);
      if (renovar) avisar(b.aviso ? "No se pudo actualizar el índice de AutoEQ" : "Índice de AutoEQ actualizado");
    } catch (e) {
      if (yo !== turno) return;
      estado.className = "peq-autoeq-estado";
      estado.innerHTML = `<span class="aviso"><i class="ti ti-wifi-off"></i> ${esc(String(e))}</span> · <button id="peq-autoeq-renovar" class="peq-autoeq-renovar">Reintentar</button>`;
      lista.innerHTML = "";
    } finally {
      clearTimeout(lento);
    }
  }

  async function aplicar(btn) {
    if (ocupado) return;
    ocupado = true;
    panel.classList.add("ocupado");
    const ruta = btn.dataset.ruta;
    const antes = btn.innerHTML;
    btn.innerHTML = `<i class="ti ti-loader-2 gira"></i> ${btn.querySelector(".guardado") ? "Cargando" : "Descargando"}…`;
    if (modo === "medida") return cargarMedida(ruta, btn, antes);
    try {
      const a = await invoke("autoeq_aplicar", { ruta });
      const e = a.entrada;
      const notas = [
        `AutoEQ · medido por ${e.fuente}${e.equipo ? " con " + e.equipo : ""}${e.tipo ? " · " + (TIPO[e.tipo] || e.tipo) : ""}. ` +
          (a.sin_red ? "Leído del perfil guardado." : "Descargado y guardado para usarlo sin conexión."),
      ];
      if (a.medida === "cargada") notas.push("También se carga su medida: en gris tal cual, en naranja con la EQ.");
      if (a.medida === "conservada") notas.push("Se conserva la medida de auriculares que tenías cargada.");
      if (a.medida === "no_hay") notas.push(`AutoEQ no publica la medida de ${e.fuente}: no se dibujan los auriculares.`);
      const b = paraB;
      paraB = false;
      cerrar();
      if (b) {
        // Perfil B de la comparación A/B: no toca tu EQ.
        if (await window.peqPerfilBImportado(a.importacion)) avisar(`B: ${e.modelo} (${e.fuente}, AutoEQ)`);
      } else if (await window.peqAdoptarImportado(a.importacion, notas)) {
        avisar(`Perfil de AutoEQ aplicado: ${e.modelo} (${e.fuente})`);
      }
    } catch (err) {
      btn.innerHTML = antes;
      avisar(String(err));
    } finally {
      ocupado = false;
      panel.classList.remove("ocupado");
    }
  }

  // Solo la medida: se dibuja en la gráfica (gris, y naranja con la EQ) y
  // sirve para «Crear desde mi EQ…»; los filtros no cambian.
  async function cargarMedida(ruta, btn, antes) {
    try {
      const m = await invoke("autoeq_medida", { ruta });
      const e = m.entrada;
      cerrar();
      window.peqMedidaCargada(m.vista);
      avisar(
        `Medida cargada: ${e.modelo} (${e.fuente}${e.equipo ? ", " + e.equipo : ""})` +
          (m.sin_red ? " · guardada" : " · descargada de AutoEQ"),
      );
    } catch (err) {
      btn.innerHTML = antes;
      avisar(String(err));
    } finally {
      ocupado = false;
      panel.classList.remove("ocupado");
    }
  }

  // Con `paraB`, el perfil elegido va al lado B de la comparación A/B en
  // vez de a la EQ.
  let paraB = false;
  const PISTA_TEXTO = entrada.placeholder;
  window.autoeqParaB = () => {
    abrir();
    paraB = true;
    entrada.placeholder = "Auriculares para el perfil B de la comparación";
  };

  window.autoeqMedidas = () => {
    if (!panel.hidden && modo === "medida") return cerrar();
    abrir("medida");
  };

  function abrir(m = "perfil") {
    paraB = false;
    if (modo !== m) {
      // Otra lista: lo que había no vale (y no se ve un instante).
      turno++;
      lista.innerHTML = "";
      estado.innerHTML = "";
    }
    modo = m;
    panel.classList.toggle("modo-medida", m === "medida");
    pie.innerHTML = m === "medida" ? PIE_MEDIDA : PIE_PERFIL;
    entrada.placeholder = m === "medida" ? "Auriculares cuya medida quieres ver" : PISTA_TEXTO;
    $("peq-presets").hidden = true;
    panel.hidden = false;
    entrada.focus();
    entrada.select();
    buscar(false);
  }
  function cerrar() {
    panel.hidden = true;
    if (!ocupado) paraB = false;
  }

  boton.addEventListener("click", (e) => {
    e.stopPropagation();
    panel.hidden || modo !== "perfil" ? abrir() : cerrar();
  });
  panel.addEventListener("click", (e) => {
    e.stopPropagation();
    if (e.target.closest("#peq-autoeq-renovar")) return buscar(true);
    if (e.target.closest("#peq-autoeq-archivo")) {
      cerrar();
      return window.peqCargarMedidaArchivo();
    }
    const f = e.target.closest(".peq-autoeq-fuente");
    if (f) aplicar(f);
  });
  document.addEventListener("click", () => !ocupado && cerrar());
  $("btn-peq").addEventListener("click", cerrar);

  entrada.addEventListener("input", () => {
    clearTimeout(espera);
    espera = setTimeout(() => buscar(false), PAUSA_BUSQUEDA_MS);
  });

  // Teclado: Intro aplica la fuente recomendada del primer modelo; las
  // flechas recorren las fuentes; Escape cierra.
  panel.addEventListener("keydown", (e) => {
    const botones = [...lista.querySelectorAll(".peq-autoeq-fuente")];
    const i = botones.indexOf(document.activeElement);
    if (e.key === "Escape") {
      e.preventDefault();
      cerrar();
      boton.focus();
    } else if (e.key === "Enter" && document.activeElement === entrada) {
      e.preventDefault();
      clearTimeout(espera);
      // Con la búsqueda de lo que hay escrito, no la de hace un momento.
      buscar(false).then(() => {
        const primero = lista.querySelector(".peq-autoeq-fuente");
        if (primero && entrada.value.trim()) aplicar(primero);
      });
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (!botones.length) return;
      e.preventDefault();
      const siguiente = e.key === "ArrowDown" ? (i < 0 ? 0 : Math.min(i + 1, botones.length - 1)) : i - 1;
      if (siguiente < 0) entrada.focus();
      else {
        botones[siguiente].focus();
        botones[siguiente].scrollIntoView({ block: "nearest" });
      }
    }
  });
})();
