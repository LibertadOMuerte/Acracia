// Buscar metadatos: para las canciones que llegan sin etiquetas o con las de un vídeo («Artista - Canción (Official
// Video)»). Se lee de izquierda a derecha: se busca, se elige a la izquierda y a la derecha sale, en tabla, lo que
// se va a cambiar (Ahora | Nuevo). Lo que ya está bien no ocupa sitio: una línea al final, que se despliega.
// - Álbum entero (con varias pistas del mismo álbum): se busca el disco en MusicBrainz, sus pistas se emparejan
//   con las de la biblioteca (por título, n.º o duración) y se escribe todo de una vez: álbum, artista del álbum,
//   fecha y carátula en todas, y título, artista y n.º en cada una.
// - Canción a canción: se busca por título y artista, o por cómo suena (huella acústica en AcoustID).
// Nada se escribe hasta pulsar Escribir; «Deshacer» devuelve los archivos a como estaban. El audio no se toca.
//
// Teclado: ↵ busca · ↑↓ eligen resultado · espacio quita o pone lo enfocado · Ctrl+↵ escribe · F2 por sonido ·
// Av Pág / Re Pág cambian de canción · Esc cierra.
"use strict";

(() => {
  const AVANCE_AUTOMATICO_MS = 700;
  const AVISO_LENTO_MS = 4000;    // si la respuesta tarda más, se dice que la espera es del servicio
  const MAX_DISCOS = 24;
  const MAX_TIRA = 60;            // con más canciones, la tira de casillas no se distingue y no sale
  const DURACION_IGUAL_S = 2;     // hasta aquí, un resultado dura lo mismo que el archivo
  // Lo que MusicBrainz no dice en español (los países normales los traduce el navegador)
  const PAISES = Object.freeze({ XW: "Todo el mundo", XE: "Europa" });
  const FORMATOS_DISCO = Object.freeze([[/Digital Media/i, "Digital"], [/Vinyl/i, "vinilo"], [/Cassette/i, "casete"]]);
  const TEXTO_ESCRIBIR = "Escribir";
  const RESERVA_ESCRIBIR_ALBUM = "Escribir 000 archivos"; // la tecla guarda el ancho de un álbum de hasta 999 archivos

  const dlg = $("dialogo-datos");
  if (!dlg) return;
  const nombreArchivo = (r) => String(r || "").split(/[\\/]/).pop();
  const anio = (f) => String(f || "").slice(0, CIFRAS_ANIO);
  const dos = (n) => (n == null || n === "" ? "--" : String(n).padStart(2, "0"));

  let modo = "cancion"; // "cancion" | "album"
  let cola = [];        // pistas a revisar (objetos de `pistas`)
  let i = 0;            // la que se ve (modo canción)
  let res = [];         // candidatos (canción) o discos (álbum) de la última búsqueda
  let elegido = -1;
  let portadaAhora = null; // data: de la carátula actual (o null)
  let hechas = new Set();
  let ocupado = false;
  let turno = 0;        // descarta respuestas viejas
  let campos = [];      // { clave, nombre, antes, nuevo, marcado, img?, cargando? }
  let parejas = [];     // modo álbum: { p, t (pista de MB o null), como, marcado }
  const discos = new Map(); // id → disco con pistas (caché)

  const actual = () => (modo === "album" ? cola[0] : cola[i]) || null;
  // Qué está pasando. Sin cambios a la vista va en grande, en el hueco de los cambios; si los hay, en el pie.
  // tipo: "" | "espera" | "ok" | "mal"
  let aviso = { texto: "", tipo: "" };
  function mensaje(texto, tipo = "") {
    aviso = { texto, tipo };
    pintarMensaje();
  }
  // Enseña `texto` mientras se espera a `fuente` y, si tarda, dice que es ella la que no contesta.
  async function esperando(texto, fuente, promesa) {
    mensaje(texto, "espera");
    const este = aviso;
    const lento = setTimeout(() => { if (aviso === este) mensaje(`${fuente} tarda en contestar. Sigo intentándolo`, "espera"); }, AVISO_LENTO_MS);
    try { return await promesa; } finally { clearTimeout(lento); }
  }
  function pintarMensaje() {
    const enHueco = $("dt-cambios-sub").hidden;
    const suena = !aviso.texto && !enHueco && plan().sonando > 0;
    const texto = suena ? (modo === "album" ? "La que suena ahora no se escribe." : "Está sonando: se podrá escribir cuando acabe.") : aviso.texto;
    $("dt-vacio").hidden = !enHueco;
    $("dt-vacio").className = "vm-vacio " + aviso.tipo;
    $("dt-vacio").textContent = enHueco ? texto : "";
    $("dt-msj").className = "vm-estado " + aviso.tipo;
    $("dt-msj").querySelector(".vm-txt").textContent = enHueco ? "" : texto;
  }

  // ---------------------------------------------------------------- modo
  // ¿Son pistas de un mismo álbum? (entonces se empieza por el álbum entero)
  function mismoAlbum(ps) {
    return ps.length > 1 && new Set(ps.map((p) => textoLlano(p.album) + "\u0001" + textoLlano(p.artista_album))).size === 1;
  }
  function ponerModo(m) {
    modo = m;
    dlg.dataset.modo = m;
    $("dt-modo-linea").querySelectorAll(".seg").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.modo === m)));
    $("dt-et-1").textContent = m === "album" ? "Álbum" : "Título";
    $("dt-sonido").hidden = m === "album";
    $("dt-paso").hidden = m === "album" || cola.length < 2;
    $("dt-archivo").hidden = m === "album";
    if (m === "album") verAlbum();
    else ver(Math.min(i, cola.length - 1));
  }

  function limpiarVista() {
    res = [];
    elegido = -1;
    campos = [];
    parejas = [];
    portadaAhora = null;
    turno++;
    pintarCola();
    pintarRes();
    pintarCambios();
    mensaje("");
  }

  // ---------------------------------------------------------------- cola de canciones (modo canción)
  // «‹ 2 de 8 ›» y una tira con una casilla por canción: escritas, la de ahora y las que faltan.
  function pintarCola() {
    const varias = cola.length > 1 && modo === "cancion";
    if (!varias) return;
    $("dt-cual").textContent = `${i + 1} de ${cola.length}`;
    $("dt-tira").hidden = cola.length > MAX_TIRA;
    if (cola.length > MAX_TIRA) return;
    $("dt-tira").innerHTML = cola.map((p, k) => `<i class="${k === i ? "aqui" : ""}${hechas.has(p.id) ? " hecha" : ""}" data-k="${k}" title="${esc(p.titulo)}"></i>`).join("");
  }

  async function ver(k) {
    i = Math.max(0, Math.min(k, cola.length - 1));
    const p = actual();
    limpiarVista();
    if (!p) return;
    $("dt-archivo").textContent = nombreArchivo(p.ruta);
    $("dt-archivo").title = p.ruta;
    let q = [p.titulo, p.artista];
    try { q = await invoke("metadatos_consulta", { titulo: p.titulo, artista: p.artista }); } catch (_) { /* tal cual */ }
    if (actual() !== p || modo !== "cancion") return;
    $("dt-titulo").value = q[0] || "";
    $("dt-artista").value = q[1] || "";
    pedirPortada(p);
    if ($("dt-titulo").value.trim()) buscar();
    else $("dt-titulo").focus();
  }

  function pedirPortada(p) {
    invoke("portada", { id: p.id }).then((u) => { if (actual() === p) { portadaAhora = u || null; pintarCambios(); } }).catch(() => {});
  }

  async function verAlbum() {
    const p = actual();
    limpiarVista();
    if (!p) return;
    let a = p.artista_album || p.artista;
    try { a = (await invoke("metadatos_consulta", { titulo: "x", artista: a }))[1]; } catch (_) { /* tal cual */ }
    if (modo !== "album") return;
    $("dt-titulo").value = p.album || "";
    $("dt-artista").value = a || "";
    pedirPortada(p);
    if ($("dt-titulo").value.trim()) buscar();
    else $("dt-titulo").focus();
  }

  // ---------------------------------------------------------------- búsqueda
  async function buscar() {
    const p = actual();
    const titulo = $("dt-titulo").value.trim(), artista = $("dt-artista").value.trim();
    if (!p) return;
    if (!titulo) { $("dt-titulo").focus(); return mensaje(modo === "album" ? "Escribe el álbum." : "Escribe el título.", "mal"); }
    if (modo === "album") {
      return pedir("Buscando el disco en MusicBrainz", () => invoke("metadatos_buscar_discos", { album: titulo, artista, cuantas: cola.length }), "MusicBrainz");
    }
    await pedir("Buscando la canción en MusicBrainz", () => invoke("metadatos_buscar", { titulo, artista, duracion: p.duracion || 0 }), "MusicBrainz");
  }

  async function porSonido() {
    const p = actual();
    if (!p || modo !== "cancion") return;
    let clave = { hay: false };
    try { clave = await invoke("metadatos_clave"); } catch (_) { /* sin clave */ }
    if (!clave.hay) {
      $("dt-clave-fila").hidden = false;
      $("dt-clave").focus();
      return mensaje("Falta la clave de AcoustID. Pégala y pulsa ↵.", "mal");
    }
    await pedir("Escuchando la canción", () => invoke("metadatos_reconocer", { id: p.id }), "AcoustID");
  }

  async function pedir(texto, f, fuente) {
    const t = ++turno, p = actual(), m = modo;
    res = [];
    elegido = -1;
    campos = [];
    parejas = [];
    pintarRes();
    pintarCambios();
    let r;
    try {
      r = await esperando(texto, fuente, f());
    } catch (e) {
      if (t !== turno) return;
      const s = String(e);
      if (/clave de AcoustID/i.test(s)) $("dt-clave-fila").hidden = false;
      return mensaje(s, "mal");
    }
    if (t !== turno || actual() !== p || modo !== m) return;
    res = r || [];
    const que = m === "album" ? ["edición", "ediciones"] : ["resultado", "resultados"];
    $("dt-res-tit").textContent = `${res.length} ${que[res.length === 1 ? 0 : 1]}`;
    $("dt-res-fuente").textContent = fuente;
    pintarRes();
    if (res.length) {
      mensaje("");
      elegir(0);
    } else {
      mensaje(fuente === "AcoustID" ? "No se reconoce. Prueba por título." : m === "album" ? "Ese disco no está en MusicBrainz. Cambia el nombre." : "Nada en MusicBrainz. Cambia el título o prueba por sonido.", "mal");
    }
  }

  const nombrePais = (codigo) => {
    if (!codigo) return "";
    if (PAISES[codigo]) return PAISES[codigo];
    try { return new Intl.DisplayNames(["es"], { type: "region" }).of(codigo); } catch (_) { return codigo; }
  };
  const nombreFormato = (f) => FORMATOS_DISCO.reduce((t, [de, a]) => t.replace(de, a), f || "");
  const distinto = (a, campo) => !!a && textoLlano(a) !== textoLlano($(campo).value);
  // Una edición: lo que la distingue de las demás. El nombre y el artista solo salen si no son los buscados.
  function textoEdicion(c) {
    const justo = c.pistas === cola.length;
    return {
      nombre: [distinto(c.titulo, "dt-titulo") && c.titulo, distinto(c.artista, "dt-artista") && c.artista].filter(Boolean).join(" · "),
      cabeza: [anio(c.fecha) || "Sin año", nombreFormato(c.formato)].filter(Boolean).join(" · "),
      medida: !c.pistas ? "" : `${justo ? "√ " : ""}${c.pistas} ${c.pistas === 1 ? "pista" : "pistas"}`,
      justo,
      debajo: [nombrePais(c.pais), c.nota].filter(Boolean).join(" · "),
    };
  }
  function textoGrabacion(c) {
    const justo = !!(c.duracion && actual().duracion && Math.abs(c.duracion - actual().duracion) <= DURACION_IGUAL_S);
    return {
      nombre: [distinto(c.titulo, "dt-titulo") && c.titulo, distinto(c.artista, "dt-artista") && c.artista].filter(Boolean).join(" · "),
      cabeza: c.album || "Sin disco",
      medida: c.duracion ? `${justo ? "√ " : ""}${tiempo(c.duracion)}` : "",
      justo,
      debajo: [anio(c.fecha), c.tipo, c.nota, c.huella != null && `suena igual al ${c.huella} %`].filter(Boolean).join(" · "),
    };
  }
  function pintarRes() {
    $("dt-res-sub").hidden = !res.length;
    $("dt-res").innerHTML = res.map((c, k) => {
      const x = modo === "album" ? textoEdicion(c) : textoGrabacion(c);
      return `<button type="button" class="vm-op dt-c" role="option" data-k="${k}" aria-selected="${k === elegido}">` +
        `${x.nombre ? `<span class="nombre">${esc(x.nombre)}</span>` : ""}<span class="t">${esc(x.cabeza)}</span><span class="medida${x.justo ? " justo" : ""}">${x.medida}</span>` +
        `${x.debajo ? `<span class="d">${esc(x.debajo)}</span>` : ""}</button>`;
    }).join("");
  }

  // ---------------------------------------------------------------- cambios propuestos
  // `antes` null: no se sabe (la biblioteca no guarda la fecha)
  const fila = (clave, nombre, antes, nuevo) => {
    const a = antes == null ? "" : String(antes), n = nuevo == null ? "" : String(nuevo);
    if (!n || a === n) return null;
    return { clave, nombre, antes: antes == null && clave === "fecha" ? null : a, nuevo, marcado: true };
  };
  function filaCaratula(c) {
    return c.lanzamiento || c.id ? { clave: "caratula", nombre: "Carátula", antes: "", nuevo: "", marcado: !portadaAhora, cargando: true } : null;
  }
  function pedirCaratula(lanzamiento, grupo, c) {
    const t = turno;
    const quitar = () => { campos = campos.filter((x) => x.clave !== "caratula"); pintarCambios(); };
    invoke("metadatos_caratula", { lanzamiento, grupo }).then((u) => {
      if (t !== turno || res[elegido] !== c) return;
      const f = campos.find((x) => x.clave === "caratula");
      if (!f) return;
      if (!u) return quitar();
      f.cargando = false;
      f.img = u;
      pintarCambios();
    }).catch(() => { if (t === turno && res[elegido] === c) quitar(); });
  }

  function elegir(k, enfocar) {
    if (k < 0 || k >= res.length) return;
    elegido = k;
    const c = res[k], p = actual();
    $("dt-res").querySelectorAll(".dt-c").forEach((b) => {
      const si = Number(b.dataset.k) === k;
      b.setAttribute("aria-selected", String(si));
      if (si) { b.scrollIntoView({ block: "nearest" }); if (enfocar) b.focus(); }
    });
    if (!c || !p) return pintarCambios();
    if (modo === "album") return elegirDisco(c);
    campos = [
      fila("titulo", "Título", p.titulo, c.titulo),
      fila("artista", "Artista", p.artista, c.artista),
      fila("album", "Álbum", p.album, c.album),
      fila("artista_album", "Artista del álbum", p.artista_album, c.artista_album),
      fila("numero", "N.º", p.numero, c.numero),
      c.discos > 1 ? fila("disco", "Disco", p.disco, c.disco) : null,
      fila("fecha", "Fecha", null, c.fecha),
      filaCaratula(c),
    ].filter(Boolean);
    pintarCambios();
    if (c.lanzamiento) pedirCaratula(c.lanzamiento, c.grupo, c);
  }

  // ---------------------------------------------------------------- álbum entero
  async function elegirDisco(d) {
    const t = turno;
    campos = [];
    parejas = [];
    pintarCambios();
    let rel = discos.get(d.id);
    if (!rel) {
      try {
        rel = await esperando("Leyendo las pistas del disco", "MusicBrainz", invoke("metadatos_disco", { id: d.id }));
        if (t !== turno) return;
        if (discos.size >= MAX_DISCOS) discos.delete(discos.keys().next().value);
        discos.set(d.id, rel);
      } catch (e) {
        if (t === turno && res[elegido] === d) mensaje(String(e), "mal");
        return;
      }
      if (t !== turno || res[elegido] !== d) return;
    }
    const varios = new Set(rel.pistas.map((x) => x.disco)).size > 1;
    // en todas: lo del disco (lo de ahora, el más repetido entre las pistas)
    const comun = (k) => {
      const n = new Map();
      for (const x of cola) n.set(x[k] || "", (n.get(x[k] || "") || 0) + 1);
      const vals = [...n.keys()];
      return vals.length > 1 ? `${vals.length} distintos` : vals[0];
    };
    campos = [
      fila("album", "Álbum", comun("album"), rel.titulo),
      fila("artista_album", "Artista del álbum", comun("artista_album"), rel.artista),
      fila("fecha", "Fecha", null, rel.fecha),
      filaCaratula(d),
    ].filter(Boolean);
    parejas = emparejarPistas(cola, rel.pistas).map((x) => ({ ...x, varios, marcado: true }));
    juntarArtista();
    pintarCambios();
    mensaje("");
    pedirCaratula(d.id, d.grupo, d);
  }

  // Si el artista cambia igual en todas las pistas, es un solo cambio y no uno por pista.
  function juntarArtista() {
    const con = parejas.filter((x) => x.t);
    if (!con.length || new Set(con.map((x) => x.p.artista)).size > 1 || new Set(con.map((x) => x.t.artista)).size > 1) return;
    const f = fila("artista", "Artista", con[0].p.artista, con[0].t.artista);
    if (f) campos.splice(campos.findIndex((x) => x.clave === "fecha" || x.clave === "caratula"), 0, f);
  }
  const artistaJunto = () => modo === "album" && campos.some((f) => f.clave === "artista");

  // ---------------------------------------------------------------- dibujo de los cambios
  const caja = (marcado, cargando) => `<span class="dt-chk" aria-hidden="true">${cargando ? "…" : marcado ? "■" : "□"}</span>`;
  const figura = (url, texto) => (url ? `<img class="dt-img" src="${esc(url)}" alt="${texto}">` : `<span class="dt-img sin">Sin carátula</span>`);
  function filaCampo(f, k) {
    const ahora = f.clave === "caratula" ? figura(portadaAhora, "Carátula de ahora") : f.antes == null ? '<span class="nota">La que tenga</span>' : f.antes ? esc(f.antes) : '<span class="nota">Vacío</span>';
    const nuevo = f.clave !== "caratula" ? esc(String(f.nuevo)) : f.cargando ? '<span class="dt-img sin">Buscando…</span>' : figura(f.img, "Carátula nueva");
    return `<li><button type="button" id="dt-f-${k}" class="dt-f${f.marcado || f.cargando ? "" : " fuera"}" data-k="${k}" role="checkbox" aria-checked="${!!f.marcado}"${f.cargando ? " disabled" : ""}>` +
      `${caja(f.marcado, f.cargando)}<span class="n">${f.nombre}</span><span class="ahora">${ahora}</span><span class="nuevo">${nuevo}</span></button></li>`;
  }
  // «01»; con varios discos, «2-01»
  const numero = (x, t) => `${x.varios ? `${t.disco || 1}-` : ""}${dos(t.numero)}`;
  function filaPareja(x, k) {
    const cam = cambiosPareja(x);
    const artista = cam.find((f) => f.clave === "artista");
    const dudosa = x.como === "duración" || x.como === "n.º";
    const de = (a) => (artista ? `<span class="nota">${esc(a)}</span>` : "");
    const antes = numero(x, x.p), despues = x.t ? numero(x, x.t) : antes;
    const nuevo = !x.t ? '<span class="nota ojo">No está en esta edición</span>'
      : !cam.length ? "" : `${esc(x.t.titulo)}${de(x.t.artista)}${dudosa ? `<span class="nota ojo">Emparejada por ${x.como}: compruébala</span>` : ""}`;
    return `<li><button type="button" id="dt-pt-${k}" class="dt-f${x.marcado ? "" : " fuera"}" data-p="${k}" role="checkbox" aria-checked="${x.marcado}" title="${esc(nombreArchivo(x.p.ruta))}">` +
      `${caja(x.marcado)}<span class="n">${antes === despues ? antes : `${antes} → ${despues}`}</span><span class="ahora">${esc(x.p.titulo)}${de(x.p.artista)}</span><span class="nuevo">${nuevo}</span></button></li>`;
  }

  // lo que cambia en una pista emparejada (título, artista, n.º y disco)
  function cambiosPareja(x) {
    if (!x.t) return [];
    const p = x.p, t = x.t;
    return [
      fila("titulo", "Título", p.titulo, t.titulo),
      artistaJunto() ? null : fila("artista", "Artista", p.artista, t.artista),
      fila("numero", "N.º", p.numero, t.numero),
      x.varios ? fila("disco", "Disco", p.disco, t.disco) : null,
    ].filter(Boolean);
  }

  let verIguales = false; // las pistas que no cambian, desplegadas
  function pintarCambios() {
    const c = res[elegido];
    const hay = !!c && (modo === "cancion" || parejas.length > 0);
    $("dt-cambios-sub").hidden = !hay;
    pintarMensaje();
    if (!hay) { pintarBoton(); return; }
    const foco = document.activeElement && document.activeElement.closest && document.activeElement.closest("#dt-cambios-sub button");
    const focoId = foco ? foco.id : null;
    $("dt-campos").innerHTML = campos.map(filaCampo).join("");
    const lista = modo === "album" ? parejas.map((x, k) => ({ x, k, igual: !!x.t && !cambiosPareja(x).length })) : [];
    const iguales = lista.filter((o) => o.igual), cambian = lista.filter((o) => !o.igual);
    $("dt-pistas").hidden = !cambian.length;
    $("dt-pistas-tit").hidden = !cambian.length;
    $("dt-pistas").innerHTML = cambian.map((o) => filaPareja(o.x, o.k)).join("");
    $("dt-tcab").hidden = !campos.length && !cambian.length;
    $("dt-nada").hidden = !$("dt-tcab").hidden;
    $("dt-iguales-bt").hidden = !iguales.length;
    $("dt-iguales-bt").setAttribute("aria-expanded", String(verIguales));
    $("dt-iguales-bt").textContent = `${verIguales ? "▾" : "▸"} ${iguales.length === 1 ? "1 título ya está bien" : `${iguales.length} títulos ya están bien`}`;
    $("dt-iguales").hidden = !iguales.length || !verIguales;
    $("dt-iguales").innerHTML = verIguales ? iguales.map((o) => filaPareja(o.x, o.k)).join("") : "";
    if (focoId) { const b = $(focoId); if (b) b.focus(); }
    pintarBoton();
  }

  // Archivos que se escribirían (y los cambios de cada uno).
  function plan() {
    const c = res[elegido];
    if (!c) return { cambios: [], caratula: null, sonando: 0 };
    const sonando = window.pistaSonando ? window.pistaSonando() : null;
    const comunes = campos.filter((f) => f.marcado && !f.cargando);
    const conCaratula = comunes.some((f) => f.clave === "caratula");
    const caratula = conCaratula ? (modo === "album" ? { lanzamiento: c.id, grupo: c.grupo } : { lanzamiento: c.lanzamiento, grupo: c.grupo }) : null;
    const vacio = (ruta) => ({ ruta, titulo: null, artista: null, album: null, artista_album: null, numero: null, disco: null, fecha: null });
    const out = [];
    let suena = 0;
    const meter = (p, fs) => {
      const cam = vacio(p.ruta);
      for (const f of fs) if (f.clave !== "caratula") cam[f.clave] = f.nuevo;
      if (!fs.length) return;
      if (p.id === sonando) { suena++; return; }
      out.push(cam);
    };
    if (modo === "album") {
      for (const x of parejas) {
        if (!x.marcado) continue;
        // lo común solo si cambia en esta pista
        const propios = comunes.filter((f) => f.clave !== "artista" || x.t).filter((f) => f.clave === "caratula" || f.clave === "fecha" || String(x.p[f.clave] ?? "") !== String(f.nuevo));
        meter(x.p, [...propios, ...cambiosPareja(x)]);
      }
    } else if (actual()) {
      meter(actual(), comunes);
    }
    return { cambios: out, caratula, sonando: suena };
  }

  function pintarBoton() {
    const n = plan().cambios.length;
    const b = $("dt-aplicar");
    b.disabled = !n || ocupado;
    const texto = !n ? TEXTO_ESCRIBIR : modo === "album" ? `${TEXTO_ESCRIBIR} ${n} ${n === 1 ? "archivo" : "archivos"}` : TEXTO_ESCRIBIR;
    textoEstable(b.querySelector(".t"), texto, modo === "album" ? [TEXTO_ESCRIBIR, RESERVA_ESCRIBIR_ALBUM] : [TEXTO_ESCRIBIR]);
  }

  function alternar(b) {
    if (b.dataset.p != null) {
      const x = parejas[Number(b.dataset.p)];
      if (x) x.marcado = !x.marcado;
    } else {
      const f = campos[Number(b.dataset.k)];
      if (!f || f.cargando) return;
      f.marcado = !f.marcado;
    }
    pintarCambios();
  }

  // ---------------------------------------------------------------- escribir
  async function aplicar() {
    if (ocupado || $("dt-aplicar").disabled) return;
    const { cambios, caratula, sonando } = plan();
    if (!cambios.length) return mensaje(sonando ? "Suena ahora. Cámbiala cuando acabe." : "Nada que escribir.", "mal");
    const p = actual();
    ocupado = true;
    $("dt-aplicar").disabled = true;
    mensaje(cambios.length > 1 ? `Escribiendo ${cambios.length} archivos` : "Escribiendo", "espera");
    let r;
    try {
      r = await invoke("metadatos_escribir", { cambios, caratula });
    } catch (e) {
      r = { escritos: 0, errores: [String(e)] };
    }
    ocupado = false;
    await cargarPistas();
    await pintarDeshacer();
    if (!r.escritos) {
      mensaje(r.errores[0] || "No se pudo escribir.", "mal");
      return pintarCambios();
    }
    const releer = (x) => pistaPorRuta(x.ruta) || x;
    const salto = sonando ? ` Se saltó la que suena.` : "";
    if (modo === "album") {
      cola = cola.map(releer);
      const actualizadas = new Set(r.actualizadas);
      for (const x of cola) {
        if (actualizadas.has(x.ruta)) hechas.add(x.id);
      }
      pintarCola();
      mensaje(r.errores.length ? `Escritos ${r.escritos}, salvo: ${r.errores[0]}` : `${r.escritos === 1 ? "1 archivo escrito" : `${r.escritos} archivos escritos`}.${salto}`, r.errores.length ? "mal" : "ok");
      res = []; elegido = -1; campos = []; parejas = [];
      pintarRes(); pintarCambios();
      return;
    }
    hechas.add(p.id);
    cola[i] = releer(p);
    const siguiente = cola.findIndex((x, k) => k > i && !hechas.has(x.id));
    if (r.errores.length) mensaje(`Escrito, salvo: ${r.errores[0]}`, "mal");
    else mensaje(siguiente >= 0 ? "Escrito. Siguiente…" : "Escrito.", "ok");
    if (siguiente >= 0) {
      setTimeout(() => { if (dlg.open && !ocupado && modo === "cancion") ver(siguiente); }, AVANCE_AUTOMATICO_MS);
    } else {
      res = []; elegido = -1; campos = [];
      pintarRes(); pintarCambios(); pintarCola();
    }
  }

  async function pintarDeshacer() {
    let n = 0;
    try {
      n = await invoke("etiquetas_hay_deshacer");
    } catch (e) {
      avisar("No se pudo leer el historial de etiquetas. " + e);
    }
    $("dt-deshacer").hidden = !n;
  }

  // ---------------------------------------------------------------- eventos
  $("dt-busca").addEventListener("submit", (e) => { e.preventDefault(); buscar(); });
  $("dt-sonido").addEventListener("click", porSonido);
  $("dt-modo-linea").addEventListener("click", (e) => {
    const b = e.target.closest(".seg[data-modo]");
    if (b && b.dataset.modo !== modo) ponerModo(b.dataset.modo);
  });
  $("dt-clave-fila").addEventListener("submit", async (e) => {
    e.preventDefault();
    const v = $("dt-clave").value.trim();
    if (!v) return $("dt-clave").focus();
    try { await invoke("metadatos_poner_clave", { clave: v }); } catch (err) { return mensaje(String(err), "mal"); }
    $("dt-clave-fila").hidden = true;
    porSonido();
  });
  $("dt-res").addEventListener("click", (e) => {
    const b = e.target.closest(".dt-c");
    if (b) elegir(Number(b.dataset.k));
  });
  for (const id of ["dt-campos", "dt-pistas", "dt-iguales"]) {
    $(id).addEventListener("click", (e) => {
      const b = e.target.closest(".dt-f");
      if (b) alternar(b);
    });
  }
  $("dt-iguales-bt").addEventListener("click", () => { verIguales = !verIguales; pintarCambios(); });
  $("dt-tira").addEventListener("click", (e) => {
    const c = e.target.closest("i");
    if (c) ver(Number(c.dataset.k));
  });
  const otra = (paso) => ver((i + paso + cola.length) % cola.length);
  $("dt-anterior").addEventListener("click", () => otra(-1));
  $("dt-siguiente").addEventListener("click", () => otra(1));
  $("dt-aplicar").addEventListener("click", aplicar);
  $("dt-deshacer").addEventListener("click", async () => {
    $("dt-deshacer").disabled = true;
    let r;
    try { r = await invoke("etiquetas_deshacer"); } catch (e) { r = { escritos: 0, errores: [String(e)] }; }
    $("dt-deshacer").disabled = false;
    await cargarPistas();
    await pintarDeshacer();
    cola = cola.map((p) => pistaPorRuta(p.ruta) || p);
    hechas.clear();
    if (modo === "album") await verAlbum(); else await ver(i);
    const mal = r.errores && r.errores.length;
    mensaje(mal ? `Deshecho a medias: ${r.errores[0]}` : r.escritos > 1 ? `Deshecho: ${r.escritos} archivos como antes.` : "Deshecho.", mal ? "mal" : "ok");
  });
  $("dt-cerrar").addEventListener("click", () => dlg.close());
  dlg.addEventListener("close", () => { turno++; discos.clear(); });

  // Teclado de la consola. Las teclas que se usan aquí no llegan al resto de la app (espacio = pausa, etc.).
  dlg.addEventListener("keydown", (e) => {
    const enTexto = e.target.tagName === "INPUT";
    const flecha = e.key === "ArrowDown" || e.key === "ArrowUp";
    const enLista = e.target.closest && e.target.closest("#dt-cambios-sub");
    let hecho = true;
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) aplicar();
    else if (e.key === "F2") porSonido();
    else if (e.key === "PageDown" && cola.length > 1 && modo === "cancion") otra(1);
    else if (e.key === "PageUp" && cola.length > 1 && modo === "cancion") otra(-1);
    else if (flecha && enLista) {
      const botones = [...enLista.querySelectorAll("button:not(:disabled)")].filter((b) => b.offsetParent);
      const k = botones.indexOf(e.target) + (e.key === "ArrowDown" ? 1 : -1);
      if (botones[k]) botones[k].focus();
    } else if (flecha && res.length) {
      elegir(Math.max(0, Math.min(res.length - 1, elegido + (e.key === "ArrowDown" ? 1 : -1))), !enTexto);
    } else if (e.key === " " && !enTexto && e.target.closest && e.target.closest(".dt-f")) alternar(e.target.closest(".dt-f"));
    else hecho = false;
    if (hecho) { e.preventDefault(); e.stopPropagation(); }
    else if (e.key === " " && !enTexto) e.stopPropagation(); // espacio en un botón: lo pulsa, no pausa la música
  });

  // ids: las pistas a revisar; sin ids, las que parecen no tener datos
  window.abrirDatos = async (ids) => {
    let lista = ids;
    if (!lista) {
      try { lista = await invoke("metadatos_sin_datos"); } catch (_) { lista = []; }
    }
    const porId = new Map(pistas.map((p) => [p.id, p]));
    cola = lista.map((id) => porId.get(id)).filter(Boolean);
    hechas = new Set();
    i = 0;
    verIguales = false;
    $("dt-clave-fila").hidden = true;
    if (!dlg.open) dlg.showModal();
    pintarDeshacer();
    const hay = cola.length > 0;
    $("dt-busca").hidden = !hay;
    $("dt-buscar").disabled = !hay;
    $("dt-sonido").disabled = !hay;
    $("dt-modo-linea").hidden = cola.length < 2;
    if (!hay) {
      $("dt-archivo").textContent = "";
      $("dt-paso").hidden = true;
      modo = "cancion";
      limpiarVista();
      return mensaje(ids ? "Esa pista ya no está." : "Todas tus canciones tienen datos.", "ok");
    }
    ponerModo(mismoAlbum(cola) ? "album" : "cancion");
  };
})();
