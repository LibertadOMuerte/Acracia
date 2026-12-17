// Revisar álbumes: encuentra álbumes partidos por etiquetas distintas, los busca en MusicBrainz y, si la persona
// lo confirma, escribe en los archivos el nombre del álbum (y el artista del álbum y el número de pista) correctos.
// Lo de antes queda guardado: «Deshacer el último cambio» devuelve los archivos a como estaban.
//
// Solo un caso: álbumes que la app ya junta (mismo nombre sin signos, mayúsculas ni acentos) pero cuyos archivos
// dicen cosas distintas («Where Do We Go?» / «Where Do We Go»). Las ediciones con otro nombre («Bodypop» y
// «Bodypop (Special Edition)») son álbumes distintos y nunca se juntan.
"use strict";

(() => {
  const MAX_CAMBIOS_VISIBLES = 6;   // los demás se resumen en «y N más»
  const MAX_ERRORES_VISIBLES = 4;
  const COINCIDENCIA_MINIMA = 0.8;  // parte de tus pistas que debe estar en el disco de MusicBrainz

  const dlg = $("dialogo-revisar"), lista = $("rev-lista");
  const pl = (n, uno, varios) => `${n} ${n === 1 ? uno : varios}`;

  function nombresDe(a) {
    const m = new Map();
    for (const p of a.pistas) m.set(p.album || "", (m.get(p.album || "") || 0) + 1);
    return [...m].sort((x, y) => y[1] - x[1] || y[0].length - x[0].length);
  }

  // ---------------------------------------------------------------- candidatos
  // La agrupación ya detectó las variantes. Solo al abrir la revisión
  // necesitamos contarlas y elegir la grafía preferida.
  function candidatos() {
    const res = [];
    for (const a of window.gruposAlbumes()) {
      if (!a.variantes) continue;
      const recuento = nombresDe(a);
      const nombres = recuento.map(([nombre]) => nombre);
      res.push({ clave: a.clave, artista: a.artista, pistas: a.pistas, recuento, nombres, preferido: nombres[0] });
    }
    return res.sort((x, y) => x.artista.localeCompare(y.artista, "es", { sensitivity: "base" }));
  }

  // ---------------------------------------------------------------- propuesta de cambios
  // Título que se escribe: el de MusicBrainz, salvo que alguno de los archivos ya lo tenga casi igual (comillas
  // tipográficas ’ frente a '): entonces se respeta el de los archivos.
  function tituloFinal(c, mb) {
    if (c.nombres.includes(mb)) return mb;
    const recto = mb.replace(/[’‘]/g, "'").replace(/[“”]/g, '"');
    if (c.nombres.includes(recto)) return recto;
    return mb;
  }
  function proponer(c, objetivo, rel) {
    const sonando = window.pistaSonando ? window.pistaSonando() : null;
    const artista = c.artista;
    const varios = rel && new Set(rel.pistas.map((t) => t.disco)).size > 1;
    const cambios = [], fuera = [];
    for (const p of c.pistas) {
      const cam = { ruta: p.ruta, album: null, artista_album: null, numero: null, disco: null };
      const detalle = [];
      if ((p.album || "") !== objetivo) { cam.album = objetivo; detalle.push(`álbum «${p.album || "—"}» → «${objetivo}»`); }
      if ((p.artista_album || "") !== artista) { cam.artista_album = artista; detalle.push(`artista del álbum → «${artista}»`); }
      if (rel && cam.album) {
        // número y disco del lanzamiento, solo en los archivos que ya se cambian
        const t = rel.pistas.find((x) => mismoTitulo(p.titulo, x.titulo));
        if (t && t.numero !== p.numero) { cam.numero = t.numero; detalle.push(`n.º ${p.numero ?? "—"} → ${t.numero}`); }
        if (t && varios && t.disco !== (p.disco || 1)) { cam.disco = t.disco; detalle.push(`disco ${p.disco || 1} → ${t.disco}`); }
      }
      if (!detalle.length) continue;
      if (p.id === sonando) { fuera.push(p); continue; }
      cambios.push({ cam, p, detalle });
    }
    return { cambios, fuera, objetivo };
  }

  // ---------------------------------------------------------------- dibujo
  let cands = [];
  const estado = new Map(); // clave → { fase, rel, prop, error }


  function pintar() {
    cands = candidatos();
    $("rev-vacio").hidden = cands.length > 0;
    $("rev-buscar-todo").hidden = !cands.some((c) => !estado.get(c.clave));
    lista.innerHTML = cands.map((c, i) => {
      const nombres = c.recuento.map(([n, k]) => `«${esc(n)}» (${pl(k, "pista", "pistas")})`).join(" y ");
      return `<li class="rev" data-i="${i}"><div class="rev-cab"><b>${esc(c.artista)}</b> · ${esc(c.preferido)}</div>` +
        `<div class="rev-por">Escrito de dos formas: ${nombres}</div>${pintarEstado(c)}</li>`;
    }).join("");
  }

  function pintarEstado(c) {
    const st = estado.get(c.clave);
    if (!st) return `<div class="rev-acc"><button class="it" data-a="buscar">Buscar en MusicBrainz</button></div>`;
    if (st.fase === "buscando") return `<div class="rev-estado tenue">Buscando en MusicBrainz…</div>`;
    if (st.fase === "escrito") return `<div class="rev-estado ok">Hecho: ${pl(st.escritos, "archivo corregido", "archivos corregidos")}.</div>` + errores(st.errores);
    if (st.fase === "error") return `<div class="rev-estado mal">${esc(st.error)}</div><div class="rev-acc"><button class="it" data-a="buscar">Reintentar</button></div>`;
    let html = "";
    if (st.rel) {
      const r = st.rel;
      html += `<div class="rev-estado">MusicBrainz: <b>«${esc(r.titulo)}»</b> · ${esc(r.artista)}${r.fecha ? ` · ${esc(r.fecha.slice(0, CIFRAS_ANIO))}` : ""} · ${pl(r.pistas.length, "pista", "pistas")}. ` +
        `Coinciden ${r.coinciden} de ${st.total} tuyas.</div>`;
    } else {
      html += `<div class="rev-estado aviso">No está en MusicBrainz.</div>`;
    }
    if (st.prop && st.prop.cambios.length) {
      const muestra = st.prop.cambios.slice(0, MAX_CAMBIOS_VISIBLES).map((x) => `<li><span class="rev-t">${esc(x.p.titulo)}</span> ${esc(x.detalle.join(" · "))}</li>`).join("");
      const mas = st.prop.cambios.length > MAX_CAMBIOS_VISIBLES ? `<li class="tenue">y ${st.prop.cambios.length - MAX_CAMBIOS_VISIBLES} más</li>` : "";
      html += `<ul class="rev-cambios">${muestra}${mas}</ul>`;
      if (st.prop.fuera.length) html += `<div class="rev-estado tenue">${pl(st.prop.fuera.length, "pista suena", "pistas suenan")} ahora: se corrige${st.prop.fuera.length === 1 ? "" : "n"} luego, al revisar otra vez.</div>`;
      html += `<div class="rev-acc"><button class="it aplicar" data-a="aplicar">${st.local ? `Usar «${esc(st.prop.objetivo)}»` : "Aplicar"} (${pl(st.prop.cambios.length, "archivo", "archivos")})</button></div>`;
    } else if (st.prop) {
      html += `<div class="rev-estado ok">Las etiquetas ya están bien.</div>`;
    } else if (st.motivo) {
      html += `<div class="rev-estado tenue">${esc(st.motivo)}</div>`;
    }
    return html;
  }
  function errores(lista) {
    if (!lista || !lista.length) return "";
    return `<ul class="rev-cambios mal">${lista.slice(0, MAX_ERRORES_VISIBLES).map((e) => `<li>${esc(e)}</li>`).join("")}${lista.length > MAX_ERRORES_VISIBLES ? `<li>y ${lista.length - MAX_ERRORES_VISIBLES} más</li>` : ""}</ul>`;
  }

  function repintarUno(c) {
    const i = cands.indexOf(c);
    const li = lista.querySelector(`.rev[data-i="${i}"]`);
    if (!li) return pintar();
    li.querySelectorAll(".rev-acc, .rev-estado, .rev-cambios").forEach((x) => x.remove());
    li.insertAdjacentHTML("beforeend", pintarEstado(c));
    $("rev-buscar-todo").hidden = !cands.some((x) => !estado.get(x.clave));
  }

  // ---------------------------------------------------------------- acciones
  async function buscar(c) {
    estado.set(c.clave, { fase: "buscando" });
    repintarUno(c);
    const titulos = [...new Set(c.pistas.map((p) => p.titulo).filter(Boolean))];
    let rel = null;
    try {
      rel = await invoke("mb_buscar_album", { artista: c.artista, albumes: c.nombres, titulos });
    } catch (e) {
      estado.set(c.clave, { fase: "error", error: String(e) });
      return repintarUno(c);
    }
    const st = { fase: "listo", rel, total: titulos.length };
    if (rel && rel.coinciden < Math.ceil(titulos.length * COINCIDENCIA_MINIMA)) {
      st.motivo = "Lo encontrado en MusicBrainz no coincide bien con tus pistas.";
      st.prop = proponer(c, c.preferido, null);
      st.local = true;
    } else if (rel) {
      st.prop = proponer(c, tituloFinal(c, rel.titulo), rel);
    } else {
      // sin MusicBrainz, se ofrece unificar con el nombre más usado (solo difieren en signos o mayúsculas)
      st.prop = proponer(c, c.preferido, null);
      st.local = true;
    }
    estado.set(c.clave, st);
    repintarUno(c);
  }

  async function aplicar(c) {
    const st = estado.get(c.clave);
    if (!st || !st.prop || !st.prop.cambios.length) return;
    const boton = lista.querySelector(`.rev[data-i="${cands.indexOf(c)}"] .aplicar`);
    if (boton) { boton.disabled = true; boton.textContent = "Escribiendo…"; }
    let r;
    try {
      r = await invoke("etiquetas_escribir", { cambios: st.prop.cambios.map((x) => x.cam) });
    } catch (e) {
      r = { escritos: 0, errores: [String(e)] };
    }
    estado.set(c.clave, { fase: "escrito", escritos: r.escritos, errores: r.errores });
    repintarUno(c);
    await cargarPistas();
    await pintarDeshacer();
  }

  async function pintarDeshacer() {
    let n = 0;
    try {
      n = await invoke("etiquetas_hay_deshacer");
    } catch (e) {
      avisar("No se pudo leer el historial de etiquetas. " + e);
    }
    $("rev-deshacer").hidden = !n;
    $("rev-deshacer").textContent = `Deshacer el último cambio (${pl(n, "archivo", "archivos")})`;
  }

  lista.addEventListener("click", (e) => {
    const b = e.target.closest("button[data-a]");
    if (!b) return;
    const c = cands[Number(b.closest(".rev").dataset.i)];
    if (!c) return;
    if (b.dataset.a === "buscar") buscar(c);
    else if (b.dataset.a === "aplicar") aplicar(c);
  });
  $("rev-buscar-todo").addEventListener("click", async () => {
    $("rev-buscar-todo").hidden = true;
    for (const c of cands) if (!estado.get(c.clave)) await buscar(c);
  });
  $("rev-deshacer").addEventListener("click", async () => {
    $("rev-deshacer").disabled = true;
    let r;
    try { r = await invoke("etiquetas_deshacer"); } catch (e) { r = { escritos: 0, errores: [String(e)] }; }
    $("rev-deshacer").disabled = false;
    estado.clear();
    await cargarPistas();
    pintar();
    await pintarDeshacer();
    avisar(r.errores && r.errores.length ? `Deshecho a medias: ${r.errores[0]}` : `Deshecho: ${pl(r.escritos, "archivo", "archivos")} como antes.`);
  });
  $("rev-cerrar").addEventListener("click", () => dlg.close());

  // abre la ventana; con un álbum, lo pone el primero y lo busca ya
  window.abrirRevisar = (clave) => {
    estado.forEach((st, k) => { if (st.fase === "escrito" || st.fase === "error") estado.delete(k); });
    pintar();
    pintarDeshacer();
    if (!dlg.open) dlg.showModal();
    if (clave) {
      const i = cands.findIndex((c) => c.clave === clave);
      if (i >= 0) {
        const li = lista.querySelector(`.rev[data-i="${i}"]`);
        li.classList.add("elegido");
        li.scrollIntoView({ block: "nearest" });
        if (!estado.get(cands[i].clave)) buscar(cands[i]);
      }
    }
  };
})();
