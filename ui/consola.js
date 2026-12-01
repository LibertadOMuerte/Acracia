// Consola del reproductor: la pantalla (reproducción con el disco y el kaiju,
// biblioteca de álbumes o PEQ), la barra de reproducción (teclas, ruta de
// señal, formato, recorrido de la pista y medidor L/R) y los atajos F2..F10.
// Los datos los sigue trayendo app.js (sondear, dibujarTabla); aquí se
// pintan y se convierten en órdenes para el motor.
"use strict";

(() => {
  const win = $("win");
  const sleeve = $("sleeve");
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const css = (v) => getComputedStyle(document.body).getPropertyValue(v).trim();
  const pad = (n) => String(n).padStart(2, "0");
  const hash = (x, y, s) => {
    let h = (x * 374761393 + y * 668265263 + s * 2147483647) | 0;
    h = (h ^ (h >>> 13)) * 1274126177 | 0;
    return (h ^ (h >>> 16)) >>> 0;
  };
  const hashTexto = (t) => {
    let h = 2166136261;
    for (let i = 0; i < t.length; i++) h = Math.imul(h ^ t.charCodeAt(i), 16777619);
    return h >>> 0;
  };

  // Preferencias de la pantalla (color, paleta, tamaño del texto). Solo
  // comodidad: sin almacenamiento todo funciona igual.
  const prefs = (() => {
    try {
      return JSON.parse(localStorage.getItem("hifi-consola") || "{}") || {};
    } catch (_) {
      return {};
    }
  })();
  const guardarPrefs = () => {
    try {
      localStorage.setItem("hifi-consola", JSON.stringify(prefs));
    } catch (_) { /* sin almacenamiento */ }
  };

  // ================================================================ vistas

  let vistaActual = "ahora";
  let vistaAntes = "ahora";
  // "ahora" (reproducción), "lib" (biblioteca) o "peq". null: la anterior.
  function vista(v) {
    if (v == null) v = vistaAntes === "peq" || vistaAntes === vistaActual ? "ahora" : vistaAntes;
    if (v === vistaActual) return;
    if (vistaActual === "peq" && window.peqAlSalir) window.peqAlSalir();
    vistaAntes = vistaActual;
    vistaActual = v;
    sleeve.dataset.view = v;
    win.dataset.vista = v;
    $("ahora").hidden = v !== "ahora";
    $("lib").hidden = v !== "lib";
    $("peq").hidden = v !== "peq";
    $("btn-peq").setAttribute("aria-pressed", String(v === "peq"));
    const enLib = v === "lib";
    $("btn-vista").title = enLib ? "Volver a la reproducción (F3)" : "Biblioteca (F3)";
    $("btn-vista").setAttribute("aria-label", enLib ? "Volver a la reproducción" : "Biblioteca");
    cerrarPops();
    if (enLib) {
      pintarBiblioteca(true);
      if (!$("buscar").matches(":focus") && modoLib === "albumes") {
        const sel = $("albumes").querySelector(".alb.sel") || $("albumes").querySelector(".alb.now");
        if (sel) sel.scrollIntoView({ block: "nearest" });
      }
    }
    if (v === "ahora") {
      pintarAhora();
      requestAnimationFrame(fitArt);
    }
  }
  window.consolaVista = vista;
  // Salir del álbum a la lista de álbumes (la tecla ‹ Álbumes y Esc).
  function volverAlbumes() {
    if (modoLib !== "albumes") modo("albumes", true);
    vista("lib");
  }
  $("ah-volver").addEventListener("click", volverAlbumes);

  $("btn-vista").addEventListener("click", () => vista(vistaActual === "lib" ? "ahora" : "lib"));
  $("btn-peq").addEventListener("click", () => {
    if (vistaActual === "peq") window.peqCerrar && window.peqCerrar();
    else if (window.peqAbrir) window.peqAbrir();
  });

  // ================================================================ álbumes

  let albumes = [];            // [{k, clave, album, artista, pistas, muestra, duracion}]
  let porClave = new Map();
  let claveDePista = new Map();
  let pistasAgrupadas = null;  // el array `pistas` del que salen

  function agrupar() {
    if (pistasAgrupadas === pistas) return;
    pistasAgrupadas = pistas;
    albumes = [];
    porClave = new Map();
    claveDePista = new Map();
    // Un álbum = mismo nombre y mismo artista del álbum, O mismo nombre y misma carpeta. Lo segundo junta
    // las pistas con invitados cuando falta la etiqueta de artista del álbum («Röyksopp» y «Röyksopp &
    // Susanne Sundfør» en Oh, Lover). Las subcarpetas CD1/Disco 2 cuentan como la carpeta del álbum.
    const raiz = new Map();
    const buscar = (k) => { while (raiz.get(k) !== k) k = raiz.get(k); return k; };
    const unir = (a, b) => { if (!raiz.has(a)) raiz.set(a, a); if (!raiz.has(b)) raiz.set(b, b); const ra = buscar(a), rb = buscar(b); if (ra !== rb) raiz.set(rb, ra); };
    // Nombres comparados sin mayúsculas, acentos ni signos: «Where Do We Go?» y «Where Do We Go» (el «?» que se
    // pierde al pasar por nombres de archivo de Windows) son el mismo álbum. Lo que va entre paréntesis sigue contando.
    const llano = (s) => normalizar(s).replace(/[^\p{L}\p{N}]+/gu, " ").trim();
    const nombreAlb = (p) => llano(p.album);
    const carpeta = (p) => {
      const partes = String(p.ruta || "").replace(/\\/g, "/").split("/");
      partes.pop();
      if (partes.length > 1 && /^(cd|dis[ck]o?|disk)[\s._-]*\d+$/i.test(partes[partes.length - 1])) partes.pop();
      return partes.join("/").toLowerCase();
    };
    const claveArt = (p) => `${llano(p.artista_album)}\u0000${nombreAlb(p)}`;
    for (const p of pistas) {
      unir(claveArt(p), claveArt(p));
      if (p.ruta && nombreAlb(p)) unir(claveArt(p), `\u0001${nombreAlb(p)}\u0000${carpeta(p)}`);
    }
    for (const p of pistas) {
      const clave = buscar(claveArt(p));
      let a = porClave.get(clave);
      if (!a) {
        a = { k: albumes.length, clave, album: p.album || "Sin álbum", artista: p.artista_album || p.artista || "", pistas: [] };
        porClave.set(clave, a);
        albumes.push(a);
      }
      a.pistas.push(p);
      claveDePista.set(p.id, clave);
    }
    for (const a of albumes) {
      // artista del álbum: el que más se repite; si empatan, el más corto (el principal, sin invitados)
      const artistas = new Map();
      for (const p of a.pistas) { const n = p.artista_album || p.artista || ""; artistas.set(n, (artistas.get(n) || 0) + 1); }
      a.artista = [...artistas].sort((x, y) => y[1] - x[1] || x[0].length - y[0].length)[0][0];
      // nombre del álbum: el que más se repite; si empatan, el más largo (el que conserva sus signos)
      const nombres = new Map();
      for (const p of a.pistas) if (p.album) nombres.set(p.album, (nombres.get(p.album) || 0) + 1);
      if (nombres.size > 1) a.album = [...nombres].sort((x, y) => y[1] - x[1] || y[0].length - x[0].length)[0][0];
      // sin número de disco = disco 1 (si no, al juntar archivos con y sin «disco 1» la pista sin él saltaba arriba)
      a.pistas.sort((x, y) => (x.disco || 1) - (y.disco || 1) || (x.numero ?? 1e9) - (y.numero ?? 1e9));
      // Formato del álbum: el de la mayoría de sus pistas.
      const cuenta = new Map();
      for (const p of a.pistas) cuenta.set(formato(p), (cuenta.get(formato(p)) || 0) + 1);
      let mejor = null, n = 0;
      for (const [f, c] of cuenta) if (c > n) { mejor = f; n = c; }
      a.muestra = a.pistas.find((p) => formato(p) === mejor) || a.pistas[0];
      a.mixto = cuenta.size > 1;
      a.duracion = a.pistas.reduce((s, p) => s + (p.duracion || 0), 0);
    }
  }

  // ================================================================ filtro por artista o género

  // {tipo: "artista" | "genero", valor} o null. Lo ponen las filas del menú «Biblioteca ▾» (barra-sup.js).
  let filtroLib = null;
  const generosDe = (p) => String(p.genero || "").split(/\s*[;,\u0000]\s*|\s+\/\s+/).map((g) => g.trim()).filter(Boolean);
  const claveGenero = (g) => normalizar(g);
  function albumPasa(a) {
    if (!filtroLib) return true;
    if (filtroLib.tipo === "artista") return a.artista === filtroLib.valor;
    return a.pistas.some((p) => generosDe(p).some((g) => claveGenero(g) === filtroLib.k));
  }
  // para la tabla de pistas (app.js)
  window.pasaFiltroLib = (p) => {
    if (!filtroLib) return true;
    agrupar();
    if (filtroLib.tipo === "artista") {
      const a = porClave.get(claveDePista.get(p.id));
      return (a && a.artista === filtroLib.valor) || p.artista === filtroLib.valor;
    }
    return generosDe(p).some((g) => claveGenero(g) === filtroLib.k);
  };
  // Artistas (de los álbumes) o géneros con cuántos álbumes tiene cada uno, ordenados por nombre.
  window.opcionesFiltroLib = (tipo) => {
    agrupar();
    const cuenta = new Map(); // clave → [nombre, n]
    for (const a of albumes) {
      const nombres = tipo === "artista" ? [a.artista].filter(Boolean) : [...new Set(a.pistas.flatMap(generosDe))];
      const vistos = new Set();
      for (const n of nombres) {
        const k = tipo === "artista" ? n : claveGenero(n);
        if (vistos.has(k)) continue;
        vistos.add(k);
        const c = cuenta.get(k);
        if (c) c[1]++;
        else cuenta.set(k, [n, 1]);
      }
    }
    return [...cuenta.values()].sort((x, y) => normalizar(x[0]).localeCompare(normalizar(y[0])));
  };
  window.filtroLib = () => filtroLib;
  // para «Revisar álbumes» (revisar.js)
  window.gruposAlbumes = () => { agrupar(); return albumes; };
  window.pistaSonando = () => sonandoId;
  window.ponerFiltroLib = (f) => {
    // k: el género ya normalizado, para no hacerlo en cada pista al filtrar
    filtroLib = f && f.valor ? { tipo: f.tipo, valor: f.valor, k: claveGenero(f.valor) } : null;
    htmlAlbumes = "";
    $("albumes").scrollTop = 0;
    dibujarTabla();          // pistas (y, por consolaPistas, los álbumes)
    pintarBiblioteca(true);
    if (window.pintarDonde) window.pintarDonde();
  };

  // ================================================================ reproducción

  let claveVista = null;   // álbum de la pantalla de reproducción
  let sonandoId = null;
  let estadoRepro = "detenido";
  let externa = false;     // suena algo que no está en la biblioteca (UPnP…)
  const escuchadas = new Set();

  function albumVisto() {
    agrupar();
    return porClave.get(claveVista) || porClave.get(claveDePista.get(sonandoId)) || albumes[0] || null;
  }

  // Devuelve si el motor aceptó la orden.
  async function reproducirAlbum(a, i, inicio = false) {
    if (!a) return false;
    claveVista = a.clave;
    let ids = a.pistas.map((p) => p.id), indice = i;
    // con el aleatorio encendido la cola sale barajada (aleatorio.js)
    if (window.colaAleatoria) ({ ids, indice } = window.colaAleatoria(ids, i, inicio));
    cola = ids;
    try {
      await invoke("reproducir", { ids: cola, indice });
      return true;
    } catch (e) {
      avisar(String(e));
      return false;
    }
  }

  // F5 con todo parado: suena el álbum de la pantalla (o el elegido en la
  // biblioteca). En la lista de pistas decide app.js (la fila elegida).
  window.consolaReproducir = async () => {
    if (vistaActual === "lib" && modoLib === "pistas") return false;
    const a = vistaActual === "lib" && libSel ? porClave.get(libSel) : albumVisto();
    if (!a) return false;
    await reproducirAlbum(a, 0, true);
    return true;
  };

  let htmlPistas = "";
  let discoDe = null;
  const iSonando = (a) => (estadoRepro === "detenido" || !a ? -1 : a.pistas.findIndex((p) => p.id === sonandoId));
  let portadaDe = null;
  let fantasma = null, fantasmaT = 0;
  let pedidaId = null, pedidaT = 0;   // pista pulsada que aún no suena (marcarPedida)
  function pintarAhora() {
    if (vistaActual !== "ahora") return;
    const a = externa ? null : albumVisto();
    $("ah-vacio").hidden = !(!pistas.length && estadoRepro === "detenido");
    $("ah-meta").hidden = $("ah-ficha").hidden = !a && !externa;
    let html = "";
    if (externa) {
      $("ah-artista").textContent = $("artista").textContent;
      $("ah-album").textContent = $("titulo").textContent;
      $("ah-fmt").innerHTML = "";
      html = `<li><button class="trk now" tabindex="-1"><span class="mk">${estadoRepro === "reproduciendo" ? "●" : ">"}</span><span class="t">${esc($("titulo").textContent)}</span></button></li>`;
      if (portadaDe !== "externa") {
        portadaDe = "externa";
        portadaExterna();
      }
    } else if (a) {
      $("ah-artista").textContent = a.artista;
      $("ah-album").textContent = a.album;
      const n = a.pistas.length, can = a.muestra && a.muestra.canales;
      // Ficha apilada, una cosa por línea, como el encarte de un CD.
      // Álbum incompleto (solo algunas pistas): la numeración de las etiquetas llega más allá de las que hay. Se
      // conserva el número real de cada pista y la cabecera lo dice, para que «1 pista» y «02» no se contradigan.
      const porDisco = new Map();
      for (const p of a.pistas) if (Number.isFinite(p.numero)) { const d = p.disco || 1, x = porDisco.get(d) || { n: 0, max: 0 }; x.n++; x.max = Math.max(x.max, p.numero); porDisco.set(d, x); }
      const incompleto = [...porDisco.values()].some((x) => x.max > x.n);
      const fmt = `<span${incompleto ? ' title="Faltan pistas: los números de las etiquetas van más allá de las que hay"' : ""}>${n} ${n === 1 ? "pista" : "pistas"}${incompleto ? " · incompleto" : ""}</span><span>${tiempo(a.duracion)}${can === 1 ? " mono" : can === 2 ? " estéreo" : ""}</span>` +
        `<span>${marcaFormato(a.muestra)}</span>${a.mixto ? '<span class="mixto">formatos mixtos</span>' : ""}` +
        // álbum partido por etiquetas distintas: enlace a «Revisar álbumes» con este álbum
        (window.candidatoDe && window.candidatoDe(a) ? '<span><button class="rev-enlace" id="ah-revisar" title="Comparar con MusicBrainz y corregir las etiquetas">Revisar etiquetas…</button></span>' : "");
      if ($("ah-fmt").innerHTML !== fmt) $("ah-fmt").innerHTML = fmt;
      const iSuena = estadoRepro === "detenido" ? -1 : a.pistas.findIndex((p) => p.id === sonandoId);
      // Álbum de varios discos: un rótulo «Disco N» antes de las pistas de cada uno (como en el libreto).
      const varios = new Set(a.pistas.map((p) => p.disco || 1)).size > 1;
      const fmtAlbum = formato(a.muestra);
      html = a.pistas
        .map((p, i) => {
          const sep = varios && (i === 0 || (a.pistas[i - 1].disco || 1) !== (p.disco || 1)) ? `<li class="disco-sep" aria-hidden="true"><span>Disco ${p.disco || 1}</span></li>` : "";
          const ahora = i === iSuena;
          const oida = escuchadas.has(p.id);
          const pide = !ahora && p.id === pedidaId;   // pulsada: hasta que empieza a sonar
          const mk = ahora ? (estadoRepro === "reproduciendo" ? "●" : ">") : pide ? "…" : oida ? "√" : "-";
          const q = calidadArchivo(p);
          return sep + `<li><button class="trk${ahora ? " now" : pide ? " pide" : oida ? " done" : ""}${!ahora && p.id === fantasma ? " saved" : ""}" data-i="${i}" title="${ahora ? "Suena ahora" : "Clic: reproducir desde aquí"}">` +
            `<span class="mk">${mk}</span><span class="t">${pad(p.numero ?? i + 1)} ${esc(p.titulo)}</span>` +
            // El formato ya está en la ficha del álbum: junto a cada pista solo si el álbum mezcla formatos, y en
            // tono discreto; las pistas que no son del formato principal del álbum se leen un poco más.
            (a.mixto ? `<span class="tf ${q}${formato(p) !== fmtAlbum ? " tf-otro" : ""}" title="${esc(formato(p))} · ${NOMBRE_CALIDAD_ARCHIVO[q]}"><span class="tx">${esc(formato(p))}</span></span>` : "") +
            `<span class="d">${tiempo(p.duracion)}</span></button></li>`;
        })
        .join("");
      if (portadaDe !== a.clave) {
        portadaDe = a.clave;
        pintarPortada(a);
      }
    }
    pintarOtros(externa ? null : a);
    const firmaDisco = externa ? "externa" : a ? `${a.clave}|${iSonando(a)}` : "";
    // (mientras prepararAlbum espera la carátula, el disco no se toca: lo pinta él, ya con ella)
    if (firmaDisco !== discoDe && !preparando) {
      discoDe = firmaDisco;
      pintarDisco();
    }
    if (html !== htmlPistas) {
      htmlPistas = html;
      $("tracks").innerHTML = html;
      const ahora = $("tracks").querySelector(".trk.now");
      if (ahora) ahora.scrollIntoView({ block: "nearest" });
    }
  }

  // La pista pulsada se marca en el acto («…»): el motor puede tardar un momento en empezarla.
  function marcarPedida(id) {
    pedidaId = id;
    clearTimeout(pedidaT);
    if (id != null) pedidaT = setTimeout(() => marcarPedida(null), 8000);
    pintarAhora();
  }
  $("tracks").addEventListener("click", async (e) => {
    const b = e.target.closest(".trk[data-i]");
    if (!b || externa) return;
    const a = albumVisto(), i = Number(b.dataset.i);
    if (a && a.pistas[i] && a.pistas[i].id !== sonandoId) marcarPedida(a.pistas[i].id);
    if (!(await reproducirAlbum(a, i))) marcarPedida(null);
  });
  // Con el preamp automático (o la protección de picos) una pista que aún no se ha medido tarda en empezar: el motor
  // mide antes su pico real. Al pararse el ratón sobre una pista, o al pulsarla, se le pide que la mida ya.
  let medirT = 0, medidaPedida = null;
  function medirAntes(i) {
    const a = externa ? null : albumVisto(), p = a && a.pistas[i];
    if (!p || p.id === medidaPedida || p.id === sonandoId) return;
    medidaPedida = p.id;
    invoke("preanalizar", { ids: a.pistas.slice(i, i + 2).map((x) => x.id) }).catch(() => {});
  }
  $("tracks").addEventListener("pointerover", (e) => {
    const b = e.target.closest(".trk[data-i]");
    clearTimeout(medirT);
    if (b) medirT = setTimeout(() => medirAntes(Number(b.dataset.i)), 120);
  });
  $("tracks").addEventListener("pointerdown", (e) => {
    const b = e.target.closest(".trk[data-i]");
    if (!b) return;
    clearTimeout(medirT);
    medirAntes(Number(b.dataset.i));
  });
  $("ah-primera").addEventListener("click", () => $("btn-primera").click());
  // Clic en el título del visor: vuelve a la vista del álbum que suena.
  $("nowTitle").addEventListener("click", () => {
    if (sonandoId == null && !externa) return;
    const clave = sonandoId != null ? claveDePista.get(sonandoId) : null;
    if (clave) claveVista = clave;
    vista("ahora");
    pintarAhora();
    const t = $("tracks").querySelector(".trk.now");
    if (t) t.scrollIntoView({ block: "nearest" });
  });

  // ---------- portada: nítida en el cuadrito, tenue sobre el disco, y de ella sale el color ----------

  const lienzoPortada = $("cover");
  const gPortada = lienzoPortada.getContext("2d", { willReadFrequently: true });
  let portadaReal = false;

  function sinPortada(clave) {
    tramaPortada(gPortada, lienzoPortada.width, clave);
    portadaReal = false;
    portadaEnDisco(null);
  }
  // Sin carátula: una trama del color del álbum (cuadros de 4 px, a la escala de antes).
  function tramaPortada(g, n, clave) {
    const h = hashTexto(clave) % 360, t = TILES[hashTexto(clave + "t") % TILES.length], k = Math.max(1, Math.round(n / 32));
    g.fillStyle = "#000";
    g.fillRect(0, 0, n, n);
    g.fillStyle = `hsl(${h} 35% 32%)`;
    for (let y = 0; y < n / k; y++) for (let x = 0; x < n / k; x++) if (t[y & 7] & (0x80 >> (x & 7))) g.fillRect(x * k, y * k, k, k);
  }
  // La carátula impresa en la etiqueta del vinilo: se guarda su luminosidad (256×256, con los niveles
  // estirados) y pintarDisco la imprime en trama de puntos con los colores de la interfaz, deslavada.
  let lumPortada = null;
  function portadaEnDisco(img) {
    lumPortada = null;
    if (img) {
      const n = 256, c = document.createElement("canvas");
      c.width = c.height = n;
      const g = c.getContext("2d", { willReadFrequently: true }), w = img.naturalWidth || img.width, h = img.naturalHeight || img.height, l = Math.min(w, h);
      g.imageSmoothingEnabled = true;
      g.imageSmoothingQuality = "high";
      g.drawImage(img, (w - l) / 2, (h - l) / 2, l, l, 0, 0, n, n);
      const d = g.getImageData(0, 0, n, n).data, L = new Float32Array(n * n), hist = new Uint32Array(256);
      for (let i = 0; i < n * n; i++) {
        const v = 0.299 * d[i * 4] + 0.587 * d[i * 4 + 1] + 0.114 * d[i * 4 + 2];
        L[i] = v;
        hist[v | 0]++;
      }
      // niveles: del 2 % al 98 %, para que una portada apagada también se lea
      let acc = 0, lo = 0, hi = 255;
      for (let k = 0; k < 256; k++) { acc += hist[k]; if (acc < n * n * 0.02) lo = k; if (acc < n * n * 0.98) hi = k; }
      const ganancia = 1 / Math.max(24, hi - lo);
      for (let i = 0; i < n * n; i++) L[i] = Math.min(1, Math.max(0, (L[i] - lo) * ganancia));
      lumPortada = { n, L };
    }
    if (modoColor !== "portada") pintarDisco();
  }

  function dibujarImagen(g, img, n) {
    g.imageSmoothingEnabled = true;
    g.imageSmoothingQuality = "high";
    g.clearRect(0, 0, n, n);
    g.drawImage(img, 0, 0, n, n);
  }
  const cargarImagen = (url) =>
    new Promise((ok) => {
      const img = new Image();
      img.onload = () => ok(img);
      img.onerror = () => ok(null);
      img.src = url;
    });
  // Carátulas ya decodificadas (las últimas abiertas o señaladas en la rejilla): al abrir un álbum no hay que esperar
  // a la imagen.
  const imagenes = new Map();
  function imagenPortada(a) {
    let p = imagenes.get(a.clave);
    if (!p) {
      p = Promise.resolve(window.caratulaAlbum ? window.caratulaAlbum(a.clave, a.pistas[0].id) : null).then((url) => (url ? cargarImagen(url) : null));
      imagenes.set(a.clave, p);
      if (imagenes.size > 24) imagenes.delete(imagenes.keys().next().value);
    }
    return p;
  }
  async function pintarPortada(a) {
    const clave = a.clave;
    const img = await imagenPortada(a);
    if (portadaDe !== clave) return;
    ponerPortada(img, clave);
  }
  // Antes de enseñar otro álbum: su carátula, su color y su disco ya puestos, para no ver un momento el disco del
  // anterior y el cambio delante. Si la carátula tarda más de medio segundo, se enseña igual y el disco cambia al
  // llegar (lo hace pintarAhora).
  let preparando = null;
  async function prepararAlbum(a) {
    if (!a || externa || portadaDe === a.clave) return;
    const clave = a.clave;
    portadaDe = preparando = clave;
    const img = await Promise.race([imagenPortada(a), new Promise((listo) => setTimeout(() => listo(undefined), 500))]);
    if (preparando === clave) preparando = null;
    if (portadaDe !== clave) return;
    if (img === undefined) {
      portadaDe = null;
      return;
    }
    ponerPortada(img, clave, false);
    discoDe = `${clave}|${iSonando(a)}`;
    cancelAnimationFrame(discoPedido);
    discoPedido = 0;
    pintarDiscoAhora();
  }
  // Lo que llega por UPnP trae su propia carátula (app.js la pone en #portada).
  function portadaExterna() {
    const img = $("portada");
    ponerPortada(img.complete && img.naturalWidth ? img : null, $("titulo").textContent);
  }
  // La carátula (o, sin ella, la trama del álbum) en el cuadrito y en el disco; con «color de la portada», de ella
  // sale el acento.
  function ponerPortada(img, clave, animado = true) {
    if (img) {
      dibujarImagen(gPortada, img, lienzoPortada.width);
      portadaReal = true;
      portadaEnDisco(img);
    } else sinPortada(clave);
    if (modoColor === "portada") aplicarColor(animado);
  }
  $("portada").addEventListener("load", () => {
    if (externa) portadaExterna();
  });

  // ================================================================ biblioteca

  let modoLib = "albumes";
  let libSel = null;
  let htmlAlbumes = "";

  function modo(m, quieto) {
    modoLib = m;
    $("lib-albumes").setAttribute("aria-pressed", String(m === "albumes"));
    $("lib-pistas").setAttribute("aria-pressed", String(m === "pistas"));
    // Los álbumes son los de toda la biblioteca: una lista se ve en pistas.
    if (m === "albumes" && listaActual && !quieto) {
      $("vista").value = "";
      $("vista").dispatchEvent(new Event("change"));
    }
    pintarBiblioteca(true);
  }
  $("lib-albumes").addEventListener("click", () => modo("albumes"));
  $("lib-pistas").addEventListener("click", () => modo("pistas"));
  window.consolaVerPistas = () => {
    if (modoLib !== "pistas") modo("pistas", true);
  };

  window.tablaVisible = () => vistaActual === "lib" && modoLib === "pistas";
  function pintarBiblioteca(forzar) {
    const hay = pistas.length > 0;
    if (window.tablaVisible() && window.pintarTablaSiFalta) window.pintarTablaSiFalta();
    $("albumes").hidden = modoLib !== "albumes" || !hay;
    $("tabla-caja").hidden = modoLib !== "pistas" || !hay;
    if (vistaActual !== "lib" && !forzar) return;
    if (modoLib === "pistas") {
      $("lib-cuenta").textContent = `${visibles.length} ${visibles.length === 1 ? "pista" : "pistas"}`;
      return;
    }
    agrupar();
    const palabras = normalizar($("buscar").value).split(/\s+/).filter(Boolean);
    const lista = albumes.filter((a) => albumPasa(a) && (!palabras.length || a.pistas.some((p) => coincide(p, palabras))))
      .sort((x, y) => compararOrden(x.artista, x.album, y.artista, y.album));
    $("lib-cuenta").textContent = `${lista.length} ${lista.length === 1 ? "álbum" : "álbumes"}`;
    const claveSuena = estadoRepro !== "detenido" ? claveDePista.get(sonandoId) : null;
    const html = lista
      .map((a) =>
        `<button class="alb${a.clave === claveSuena ? " now" : ""}${a.clave === libSel ? " sel" : ""}" data-k="${a.k}" role="listitem" ` +
        `title="${esc(a.album)}${a.artista ? " · " + esc(a.artista) : ""}. Clic o Intro: abrir (Esc vuelve)">` +
        `<canvas width="${MINI}" height="${MINI}"></canvas><span class="tapa" aria-hidden="true"></span><span class="t">${esc(a.album)}</span><span class="a">${esc(a.artista) || "&nbsp;"}</span>${marcaFormato(a.muestra)}</button>`)
      .join("");
    if (html === htmlAlbumes && $("albumes").childElementCount === lista.length) return;
    htmlAlbumes = html;
    observador.disconnect();
    $("albumes").innerHTML = html;
    for (const b of $("albumes").children) {
      const a = albumes[Number(b.dataset.k)];
      const hecha = miniaturas.get(a.clave);
      if (hecha) b.firstChild.getContext("2d").putImageData(hecha, 0, 0);
      else observador.observe(b);
    }
    bordesAlbumes();
  }

  // Bordes de la rejilla al desplazarse: se desvanecen en escalones solo del lado donde queda más por ver,
  // y al soltar la rueda la fila más cercana se asienta arriba (scroll-snap en el CSS), así no queda una
  // fila de portadas o de marcas partida por la mitad.
  function bordesAlbumes() {
    const el = $("albumes");
    el.classList.toggle("corta-arriba", el.scrollTop > 2);
    el.classList.toggle("corta-abajo", el.scrollTop + el.clientHeight < el.scrollHeight - 2);
    // la fila que queda cortada abajo se apaga entera hacia el corte, en vez de verse guillotinada
    const caja = el.getBoundingClientRect(), fondo = caja.bottom;
    let corte = 0;
    const b = primeroBajo(el, fondo + 1), r = b && b.getBoundingClientRect();
    // (si la fila empieza arriba del todo es que no cabe entera en la ventana: esa no se apaga)
    if (r && r.top < fondo && r.top > caja.top + 24) corte = fondo - r.top;
    el.style.setProperty("--fa", `${Math.max(40, Math.min(corte, el.clientHeight * 0.5))}px`);
  }
  let bordesPedidos = 0;
  $("albumes").addEventListener("scroll", () => { if (!bordesPedidos) bordesPedidos = requestAnimationFrame(() => { bordesPedidos = 0; bordesAlbumes(); }); }, { passive: true });
  new ResizeObserver(bordesAlbumes).observe($("albumes"));

  // Carátulas de la rejilla: nítidas a 160 px, pedidas al verse y guardadas.
  const MINI = 224; // px del lienzo: nítido hasta ~7 por fila en pantallas con escala
  const miniaturas = new Map();
  const observador = new IntersectionObserver(
    (entradas) => {
      for (const e of entradas) {
        if (!e.isIntersecting) continue;
        observador.unobserve(e.target);
        miniatura(e.target);
      }
    },
    { root: $("albumes"), rootMargin: "200px" },
  );
  async function miniatura(b) {
    const a = albumes[Number(b.dataset.k)];
    if (a) await portadaMini(a, b.querySelector("canvas"));
  }
  // la carátula de un álbum en un lienzo de MINI × MINI; la primera vez se pide y se guarda
  async function portadaMini(a, lienzo) {
    const g = lienzo.getContext("2d", { willReadFrequently: true });
    const hecha = miniaturas.get(a.clave);
    if (hecha) { g.putImageData(hecha, 0, 0); return; }
    const url = window.caratulaAlbum ? await window.caratulaAlbum(a.clave, a.pistas[0].id) : null;
    const img = url ? await cargarImagen(url) : null;
    if (img) dibujarImagen(g, img, MINI);
    else tramaPortada(g, MINI, a.clave);
    miniaturas.set(a.clave, g.getImageData(0, 0, MINI, MINI));
  }

  // Bajo el artista, en la columna que quedaba vacía junto a las pistas: sus otros discos de la biblioteca (portada y
  // título; clic = abrir ese álbum). Pasados MAX_OTROS, «Todos (N)» lleva a la biblioteca filtrada por el artista.
  const MAX_OTROS = 6;
  const SIN_ARTISTA = /^(|artista desconocido|varios artistas|various artists|va)$/i;
  let otrosDe = null;
  function pintarOtros(a) {
    const caja = $("ah-otros");
    const firma = a ? `${a.clave}|${albumes.length}` : "";
    if (firma === otrosDe) return;
    otrosDe = firma;
    caja.textContent = "";
    const otros = a && !SIN_ARTISTA.test(a.artista.trim())
      ? albumes.filter((x) => x !== a && x.artista === a.artista).sort((x, y) => x.album.localeCompare(y.album, "es", { numeric: true, sensitivity: "base" }))
      : [];
    if (!otros.length) return;
    const t = document.createElement("p");
    t.className = "otros-t";
    t.textContent = "Otros discos";
    caja.append(t);
    for (const x of otros.slice(0, MAX_OTROS)) {
      const b = document.createElement("button");
      b.className = "otro";
      b.dataset.clave = x.clave;
      b.title = `Abrir «${x.album}»`;
      const c = document.createElement("canvas");
      c.width = c.height = MINI;
      const n = document.createElement("span");
      n.className = "t";
      n.textContent = x.album;
      b.append(c, n);
      caja.append(b);
      portadaMini(x, c);
    }
    if (otros.length > MAX_OTROS) {
      const m = document.createElement("button");
      m.className = "otros-mas";
      m.dataset.artista = a.artista;
      m.title = "Ver todos sus discos en la biblioteca";
      m.textContent = `Todos (${otros.length + 1})`;
      caja.append(m);
    }
  }
  $("ah-ficha").addEventListener("click", (e) => {
    if (e.target.closest("#ah-revisar") && window.abrirRevisar) window.abrirRevisar(claveVista || (albumVisto() || {}).clave);
  });
  $("ah-otros").addEventListener("click", async (e) => {
    const b = e.target.closest(".otro");
    if (b) {
      libSel = claveVista = b.dataset.clave;
      await prepararAlbum(porClave.get(claveVista));
      if (claveVista !== b.dataset.clave) return;
      htmlPistas = "";
      pintarAhora();
      $("ah-carta").closest(".tracks").scrollTop = 0;
      return;
    }
    const m = e.target.closest(".otros-mas");
    if (m) {
      window.ponerFiltroLib({ tipo: "artista", valor: m.dataset.artista });
      if (modoLib !== "albumes") modo("albumes", true);
      vista("lib");
    }
  });

  function elegirAlbum(b) {
    const a = albumes[Number(b.dataset.k)];
    if (!a) return null;
    libSel = a.clave;
    claveVista = a.clave;
    for (const x of $("albumes").querySelectorAll(".alb.sel")) x.classList.remove("sel");
    b.classList.add("sel");
    // Se mide ya lo que sonaría primero (preamp automático).
    invoke("preanalizar", { ids: a.pistas.slice(0, 2).map((p) => p.id) }).catch(() => {});
    return a;
  }
  // Un clic abre el álbum en la pantalla de reproducción, sin cambiar lo que suena (para
  // escucharlo: clic en una pista, o F5 si no suena nada). Esc vuelve a los álbumes.
  let abriendo = 0;
  async function abrirAlbum(b) {
    const a = elegirAlbum(b);
    if (!a) return;
    const yo = ++abriendo;
    await prepararAlbum(a);
    if (yo !== abriendo) return;
    htmlPistas = "";
    vista("ahora");
    pintarAhora();
    const t = $("tracks").querySelector(".trk.now") || $("tracks").querySelector(".trk");
    if (t) t.scrollIntoView({ block: "nearest" });
  }
  $("albumes").addEventListener("click", (e) => {
    const b = e.target.closest(".alb");
    if (b) abrirAlbum(b);
  });
  // Al pasar por un álbum de la rejilla ya se va decodificando su carátula (para abrirlo sin esperar).
  $("albumes").addEventListener("pointerover", (e) => {
    const b = e.target.closest(".alb"), a = b && albumes[Number(b.dataset.k)];
    if (a) imagenPortada(a);
  });
  $("albumes").addEventListener("keydown", (e) => {
    const b = e.target.closest(".alb");
    if (!b) return;
    if (e.key === "Enter") {
      e.preventDefault();
      abrirAlbum(b);
      return;
    }
    // Flechas: moverse por la rejilla.
    const todos = [...$("albumes").children];
    const i = todos.indexOf(b);
    const cols = Math.max(1, getComputedStyle($("albumes")).gridTemplateColumns.split(" ").filter(Boolean).length);
    const d = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: cols, ArrowUp: -cols }[e.key];
    if (!d) return;
    e.preventDefault();
    const n = todos[Math.max(0, Math.min(todos.length - 1, i + d))];
    if (n) n.focus();
  });

  // app.js redibuja la tabla al cargar, buscar o abrir una lista.
  window.consolaPistas = () => {
    pintarBiblioteca();
    pintarAhora();
  };

  // ================================================================ estado del motor

  // símbolo grabado en la tecla: el surco y, 0,6 px abajo a la derecha, el filo claro que lo hace parecer hundido
  const grabado = (d) => `<path class="luz" transform="translate(.6 .6)" d="${d}"/><path class="surco" d="${d}"/>`;
  const ICO_PLAY = grabado("M3 1h2v1h1v1h1v1h1v1h1v2H8v1H7v1H6v1H5v1H3z");
  const ICO_PAUSA = grabado("M2 2h3v8H2zM7 2h3v8H7z");
  let posBase = 0, posT = 0, durActual = 0;
  // «44.1k 24b»: frecuencia y bits del primer paso de la ruta (el origen), para lo que llega por UPnP.
  function formatoDac(r) {
    const d = (r.pasos && r.pasos.length && r.pasos[0].detalle) || "";
    const k = d.match(/([\d.,]+)\s*kHz/), b = d.match(/(\d+)\s*bits/);
    return [k && k[1].replace(",", ".") + "k", b && b[1] + "b"].filter(Boolean).join(" ");
  }

  window.consolaAlSondear = (e, p) => {
    const antes = sonandoId;
    estadoRepro = e.reproduccion;
    const activo = e.reproduccion !== "detenido";
    const u = window.upnpPista ? window.upnpPista(e) : null;
    externa = activo && (!!u || !p);
    sonandoId = activo && p && !u ? p.id : null;
    if (pedidaId != null && sonandoId === pedidaId) { pedidaId = null; clearTimeout(pedidaT); }
    if (sonandoId !== antes) {
      if (antes != null) {
        escuchadas.add(antes);
        // La fila que deja de sonar conserva un rastro de la franja que se apaga en un segundo.
        fantasma = antes;
        clearTimeout(fantasmaT);
        fantasmaT = setTimeout(() => { fantasma = null; pintarAhora(); }, 1200);
      }
      segundos = new Map();
      if (sonandoId != null) {
        // La vista sigue al álbum que suena solo si estaba mostrando el de la pista anterior (o ninguno): si estás
        // mirando otro álbum, cambiar de pista no te lo quita de delante.
        const clave = claveDePista.get(sonandoId);
        const vistaEraLaQueSonaba = claveVista == null || antes == null || claveVista === claveDePista.get(antes);
        if (clave && vistaEraLaQueSonaba) claveVista = clave;
        if (antes != null) asentir();
      }
      if (!externa && portadaDe === "externa") portadaDe = null;
    }
    posBase = activo ? e.posicion || 0 : 0;
    posT = performance.now();
    durActual = e.duracion || (p && p.duracion) || 0;

    win.dataset.state = e.dac === "perdido" ? "error" : e.reproduccion === "reproduciendo" ? "rec" : e.reproduccion === "pausado" ? "hold" : "idle";
    const suena = e.reproduccion === "reproduciendo";
    const ico = suena ? ICO_PAUSA : ICO_PLAY;
    if ($("ico-play").innerHTML !== ico) $("ico-play").innerHTML = ico;
    const rotuloPlay = suena ? "Pausa" : e.reproduccion === "pausado" ? "Seguir" : "Reproducir";
    if ($("lbl-play").textContent !== rotuloPlay) $("lbl-play").textContent = rotuloPlay;
    $("lbl-play").classList.toggle("largo", !activo);
    $("btn-play").setAttribute("aria-pressed", String(activo));

    // Calidad en la pantallita LCD bajo las teclas: el rótulo de la calidad, su nombre y lo que recibe el DAC.
    const sig = $("sigBtn");
    let nombre;
    if (e.dac === "perdido") {
      sig.dataset.q = "err";
      nombre = "Sin DAC";
    } else if (activo && e.ruta_senal) {
      const q = calidadActual(e) || "none";
      sig.dataset.q = q;
      nombre = Q_NOMBRE[q] || "…";
    } else {
      sig.dataset.q = "none";
      nombre = activo ? "…" : "Parado";
    }
    if ($("sigName").textContent !== nombre) $("sigName").textContent = nombre;
    if ($("lcdNombre").textContent !== nombre) $("lcdNombre").textContent = nombre;
    // En la esquina, el formato del archivo que suena (en UPnP, lo que diga la ruta).
    const fmtLcd = activo ? (p && !u ? formato(p) : e.ruta_senal ? formatoDac(e.ruta_senal) : "") : "";
    if ($("lcdFmt").textContent !== fmtLcd) $("lcdFmt").textContent = fmtLcd;

    // Lo que suena, en el visor: número y título arriba; artista, álbum y lugar en el álbum debajo.
    let titulo = "", sub = "";
    if (activo && u) {
      titulo = $("titulo").textContent;
      sub = $("artista").textContent;
    } else if (activo && p) {
      const a = porClave.get(claveDePista.get(p.id));
      const n = a ? a.pistas.indexOf(p) + 1 || a.pistas.findIndex((x) => x.id === p.id) + 1 : 0;
      titulo = (p.numero != null ? String(p.numero).padStart(2, "0") + " · " : "") + (p.titulo || "");
      const discos = a ? new Set(a.pistas.map((x) => x.disco ?? 1)).size : 1;
      sub = [p.artista || p.artista_album, p.album, a && n ? `Pista ${n} de ${a.pistas.length}` : "", discos > 1 && p.disco != null ? `Disco ${p.disco}` : ""].filter(Boolean).join(" · ");
    }
    if ($("nowTitle").textContent !== titulo) $("nowTitle").textContent = titulo;
    if ($("nowSub").textContent !== sub) $("nowSub").textContent = sub;

    // Marca del Ecualizador en el menú fijo; con la EQ apagada, sus dos opciones
    // de «dónde se aplica» se ven apagadas (siguen pudiéndose pulsar para volver de Windows).
    const peqOn = window.peqActivado ? window.peqActivado() : $("peq-activado").checked;
    $("btn-peq").classList.toggle("encendido", !!peqOn);
    $("modo-eq").classList.toggle("apagada", !peqOn && !document.body.classList.contains("modo-sistema"));

    pintarNombreSalida();
    pintarAhora();
    // De lo que llega aquí, a la rejilla de álbumes solo le afecta cuál suena (su marca): se repinta cuando cambia,
    // no cada 250 ms (lo demás lo repinta quien lo cambia: buscar, filtrar, cargar la biblioteca…).
    agrupar();
    const suenaAhora = estadoRepro !== "detenido" ? claveDePista.get(sonandoId) ?? null : null;
    if (suenaAhora !== suenaEnRejilla) {
      suenaEnRejilla = suenaAhora;
      if (vistaActual === "lib" && modoLib === "albumes") pintarBiblioteca();
    }
  };
  let suenaEnRejilla;

  // ================================================================ ventanitas: ruta de señal y salida

  function cerrarPops() {
    $("sigPop").hidden = true;
    $("outPop").hidden = true;
    $("acercaPop").hidden = true;
    $("btn-banda").setAttribute("aria-expanded", "false");
    $("sigBtn").setAttribute("aria-expanded", "false");
    $("btn-salida").setAttribute("aria-expanded", "false");
  }
  // Los menús que salen de la barra crecen hacia arriba: nunca pasan de la barra superior (ni de la de título). Si no
  // caben, se desplazan por dentro.
  function ajustarPop(el) {
    if (!el || el.hidden) return;
    const abajo = (id) => { const x = $(id); if (!x) return 0; const r = x.getBoundingClientRect(); return r.height ? r.bottom : 0; };
    const techo = Math.max(abajo("titulo-barra"), abajo("sup")) + 6;
    el.style.maxHeight = `${Math.max(96, Math.floor(el.getBoundingClientRect().bottom - techo))}px`;
  }
  const ajustarPops = () => ["sigPop", "outPop", "acercaPop"].forEach((id) => ajustarPop($(id)));
  window.addEventListener("resize", ajustarPops);
  // la barra inferior cambia de alto (reducida al recorrer la biblioteca, o vuelve): los menús abiertos se reajustan
  // en cada paso de la animación
  new ResizeObserver(ajustarPops).observe(document.querySelector(".transport"));
  const popAbierto = () => !$("sigPop").hidden || !$("outPop").hidden || !$("acercaPop").hidden;
  $("sigBtn").addEventListener("click", (e) => {
    e.stopPropagation();
    const abrir = $("sigPop").hidden;
    cerrarPops();
    $("sigPop").hidden = !abrir;
    if (abrir) dibujarSenal(estado && estado.reproduccion !== "detenido" ? estado.ruta_senal : null);
    $("sigBtn").setAttribute("aria-expanded", String(abrir));
    ajustarPop($("sigPop"));
  });
  // La fila «Opciones» del menú fijo abre las Opciones (F10); la banda «Acracia», el «Acerca de».
  $("btn-opciones-barra").addEventListener("click", () => $("btn-opciones").click());
  $("btn-banda").addEventListener("click", (e) => {
    e.stopPropagation();
    const abrir = $("acercaPop").hidden;
    cerrarPops();
    if (!abrir) return;
    $("acercaPop").hidden = false;
    $("btn-banda").setAttribute("aria-expanded", "true");
    ajustarPop($("acercaPop"));
  });
  try {
    const app = window.__TAURI__ && window.__TAURI__.app;
    if (app && app.getVersion) app.getVersion().then((v) => { $("ac-version").textContent = v; }).catch(() => {});
  } catch {}
  $("btn-salida").addEventListener("click", (e) => {
    e.stopPropagation();
    const abrir = $("outPop").hidden;
    cerrarPops();
    if (!abrir) return;
    pintarSalidas();
    if (typeof pintarAtenuador === "function") pintarAtenuador();
    $("outPop").hidden = false;
    $("btn-salida").setAttribute("aria-expanded", "true");
    ajustarPop($("outPop"));
  });
  document.addEventListener("click", (e) => {
    if (popAbierto() && !e.target.closest("#sigPop, #outPop, #acercaPop, dialog")) cerrarPops();
  });

  // Cada salida en una fila: el nombre (cortado con «…» si no cabe; entero en el título) y, a la derecha, el tipo
  // corto. El paréntesis final que añade el motor («WASAPI exclusivo», «ASIO»…) pasa a ser ese tipo.
  const SUFIJO_SALIDA = /\s*\((WASAPI exclusivo|ASIO|ASIO, pasa por el mezclador de Windows|Windows, compartida|PipeWire, compartida|sin sonido, pruebas)\)\s*$/;
  function partesSalida(o) {
    const t = o.textContent, api = o.dataset.api || "", excl = o.dataset.excl === "1";
    const nombre = t.replace(SUFIJO_SALIDA, "").replace(/\(\d+\s*-\s*/, "(") || t;
    const tipo = api === "Prueba" ? "Prueba" : !excl ? (api === "ASIO" ? "ASIO compartido" : "Compartida") : api === "ASIO" ? "ASIO" : "Exclusiva";
    return { nombre, tipo: o.dataset.api ? tipo : "" };
  }
  function pintarSalidas() {
    const sel = $("dispositivo");
    const html = [...sel.options]
      .map((o, i) => {
        const { nombre, tipo } = partesSalida(o);
        return `<li><button role="menuitemradio" aria-checked="${i === sel.selectedIndex}" data-i="${i}" title="${esc(o.textContent)}"><span class="mk"></span><span class="od">${esc(nombre)}</span><span class="tipo">${esc(tipo)}</span></button></li>`;
      })
      .join("") || `<li class="spsub">No hay salidas</li>`;
    if ($("outList").innerHTML !== html) $("outList").innerHTML = html;
  }
  $("outList").addEventListener("click", (e) => {
    const b = e.target.closest("button[data-i]");
    if (!b) return;
    const sel = $("dispositivo");
    const i = Number(b.dataset.i);
    if (i === sel.selectedIndex) return;
    sel.selectedIndex = i;
    sel.dispatchEvent(new Event("change"));
    pintarSalidas();
    pintarNombreSalida();
    avisar(`Salida: ${sel.options[i].textContent}`);
  });
  // Nombre corto de la salida en el menú: «TempoTec Sonata BHD» → «Sonata». Las palabras genéricas de Windows
  // (Device, Speakers…) no cuentan: se busca la marca también entre paréntesis y, si no queda nada, va en español.
  const RELLENO = new Set(["de", "del", "la", "el", "the", "of", "y", "and", "usb", "dac", "audio", "device", "devices", "dispositivo", "speakers", "speaker",
    "headphones", "headphone", "altavoces", "auriculares", "output", "salida", "driver", "asio", "wasapi", "exclusivo", "compartido", "high", "definition", "digital", "interface"]);
  function nombreCorto(t) {
    const s = String(t || "").replace(/\((R|TM)\)/gi, ""), dentro = (s.match(/\(([^)]*)\)/) || [])[1] || "";
    const limpiar = (x) => x.split(/[\s:]+/).filter((w) => w && !RELLENO.has(w.toLowerCase()) && !/^[A-Z0-9]{1,4}$/.test(w) && /[a-zà-ÿ]{2}/i.test(w));
    for (const parte of [s.replace(/\(.*$/, ""), dentro]) {
      const p = limpiar(parte);
      if (p.length) return p.length >= 2 ? p[1] : p[0];
    }
    const l = s.toLowerCase();
    return /headphone|auricular/.test(l) ? "Auriculares" : /speaker|altavoc/.test(l) ? "Altavoces" : /usb/.test(l) ? "DAC USB" : s ? "Dispositivo" : "Salida";
  }
  function pintarNombreSalida() {
    const sel = $("dispositivo");
    const o = sel.options[sel.selectedIndex];
    const t = document.body.classList.contains("modo-sistema") ? "Windows" : nombreCorto(o && o.textContent);
    if ($("lbl-salida").textContent !== t) $("lbl-salida").textContent = t;
    $("btn-salida").title = `Salida: ${o ? o.textContent : "ninguna"}. A qué dispositivo va el audio y su volumen (F2)`;
  }

  // ================================================================ disco, kaiju y cielo

  const CELL = 8, N = 56, PX = N * CELL;
  // El disco se lee y reescribe píxel a píxel al pintarlo (papel deslavado): su contexto se crea
  // aquí con willReadFrequently, porque la primera llamada fija cómo es.
  $("disc").getContext("2d", { willReadFrequently: true });
  const go = $("over").getContext("2d");
  const TILES = [[0xAA,0x55,0xAA,0x55,0xAA,0x55,0xAA,0x55],[0xCC,0xCC,0x33,0x33,0xCC,0xCC,0x33,0x33],[0xFF,0,0xFF,0,0xFF,0,0xFF,0],
    [0xFF,0xFF,0,0,0xFF,0xFF,0,0],[0xAA,0xAA,0xAA,0xAA,0xAA,0xAA,0xAA,0xAA],[0x88,0x44,0x22,0x11,0x88,0x44,0x22,0x11],
    [0x11,0x22,0x44,0x88,0x11,0x22,0x44,0x88],[0xCC,0x66,0x33,0x99,0xCC,0x66,0x33,0x99],[0x88,0,0x22,0,0x88,0,0x22,0],
    [0xFF,0xAA,0xFF,0xAA,0xFF,0xAA,0xFF,0xAA],[0xFF,0x88,0x88,0x88,0xFF,0x88,0x88,0x88],[0xF0,0xF0,0xF0,0xF0,0x0F,0x0F,0x0F,0x0F]];
  // disco centrado en su cuadrado (la parte izquierda de la caja) y más grande; el kaiju va a su derecha
  const DC = [0.5, 0.5], DR = 0.465;
  // Kaiju: arte ASCII de Ooyamaneko. El color (el de la portada) y el brillo
  // son añadidos. Va más pequeño (KS), abajo a la derecha, asomando sobre el
  // disco, y sin relleno: entre sus caracteres se ve lo de atrás.
  const ART = ["          /           /", "         /' .,,,,  ./", "        /';'     ,/", "       / /   ,,//,`'`", "      ( ,, '_,  ,,,' ``",
    "      |    /@  ,,, ;\" `", "     /    .   ,''/' `,``", "    /   .     ./, `,, ` ;", " ,./  .   ,-,',` ,,/''\\,'", "|   /; ./,,'`,,'' |   |",
    "|     /   ','    /    |", " \\___/'   '     |     |", "   `,,'  |      /     `\\", "        /      |        ~\\", "       '       (", "      :",
    "     ; .         \\--", "   :   \\         ;"];
  const KS = 0.44, CW = 12 * KS, CH = 23 * KS, AX = 583 - 27 * CW - 2, AY = 448 - ART.length * CH - 4;
  // En el pecho, en pequeño, la A en un círculo (arte braille), como texto.
  const PECHO = `⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⣾⡄⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢀⣼⣿⣧⣶⣶⣶⣦⣤⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⣠⣾⢿⣿⣿⣿⣏⠉⠉⠛⠛⠿⣷⣕⠀⠀⠀⠀⠀⠀⢀⡀
⠀⠀⠀⠀⣠⣾⢝⠄⢀⣿⡿⠻⣿⣄⠀⠀⠀⠀⠈⢿⣧⡀⣀⣤⡾⠀⠀⠀
⠀⠀⠀⢰⣿⡡⠁⠀⠀⣿⡇⠀⠸⣿⣾⡆⠀⠀⣀⣤⣿⣿⠋⠁⠀⠀⠀⠀
⠀⠀⢀⣷⣿⠃⠀⠀⢸⣿⡇⠀⠀⠹⣿⣷⣴⡾⠟⠉⠸⣿⡇⠀⠀⠀⠀⠀
⠀⠀⢸⣿⠗⡀⠀⠀⢸⣿⠃⣠⣶⣿⠿⢿⣿⡀⠀⠀⢀⣿⡇⠀⠀⠀⠀⠀
⠀⠀⠘⡿⡄⣇⠀⣀⣾⣿⡿⠟⠋⠁⠀⠈⢻⣷⣆⡄⢸⣿⡇⠀⠀⠀⠀⠀
⠀⠀⠀⢻⣷⣿⣿⠿⣿⣧⠀⠀⠀⠀⠀⠀⠀⠻⣿⣷⣿⡟⠀⠀⠀⠀⠀⠀
⢀⣰⣾⣿⠿⣿⣿⣾⣿⠇⠀⠀⠀⠀⠀⠀⠀⢀⣼⣿⣿⣅⠀⠀⠀⠀⠀⠀
⠀⠰⠊⠁⠀⠙⠪⣿⣿⣶⣤⣄⣀⣀⣀⣤⣶⣿⠟⠋⠙⢿⣷⡄⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⢀⣿⡟⠺⠭⠭⠿⠿⠿⠟⠋⠁⠀⠀⠀⠀⠙⠏⣦⠀⠀⠀
⠀⠀⠀⠀⠀⠀⢸⡟⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀`;
  const PECHO_COL = 11.8, PECHO_FILA = 16; // centro, en celdas del kaiju
  const SPAN = ART.map((l, r) => {
    const a = l.search(/\S/), b = l.trimEnd().length - 1;
    return [a - 0.6, (r >= 13 ? 26 : b) + 0.8];
  });
  const enArte = (px, py) => {
    const r = Math.floor((py - AY) / CH), c = (px - AX) / CW;
    return r >= 0 && r < ART.length && c >= SPAN[r][0] && c <= SPAN[r][1];
  };
  const celdasArte = [];
  for (let cy = 0; cy < N; cy++) {
    for (let cx = 0; cx < N; cx++) {
      const x = (cx + 0.5) / N, y = (cy + 0.5) / N, h = hash(cx, cy, 4), d = Math.hypot(x - DC[0], y - DC[1]);
      if (enArte(x * PX, y * PX)) celdasArte.push({ cx, cy, enDisco: d <= DR + 0.01, v: h & 0xffff });
    }
  }
  // Tono (0–360) de un color CSS. El cielo lo pide en cada cuadro cuando no hay acento: se recuerda el último.
  const lienzoTono = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  let tonoVistoDe = null, tonoCalculado = 28;
  function tonoDe(color) {
    const valor = color || "#ff7a1a";
    if (valor === tonoVistoDe) return tonoCalculado;
    tonoVistoDe = valor;
    lienzoTono.clearRect(0, 0, 1, 1);
    lienzoTono.fillStyle = valor;
    lienzoTono.fillRect(0, 0, 1, 1);
    const [r, g, b] = lienzoTono.getImageData(0, 0, 1, 1).data, mx = Math.max(r, g, b), mn = Math.min(r, g, b);
    if (mx === mn) return (tonoCalculado = 28);
    const h = mx === r ? ((g - b) / (mx - mn)) % 6 : mx === g ? (b - r) / (mx - mn) + 2 : (r - g) / (mx - mn) + 4;
    return (tonoCalculado = (h * 60 + 360) % 360);
  }
  // Disco: etiqueta de vinilo impresa (al estilo de la de «Commander Tom – Are Am Eye?»): aro oscuro con el
  // texto corriendo alrededor, centro con una mancha de impresión en trama de puntos del tono de la portada,
  // letra con serifa y un filtro de papel deslavado (tinta gastada, zonas desteñidas, grano). Se pinta a 896 px,
  // sin pixelar, y gira (CSS) mientras suena. Las texturas de ruido se calculan una sola vez.
  const SERIF = "'Times New Roman', 'Liberation Serif', Times, serif";
  function hslRgb(h, s, l) {
    s /= 100;
    l /= 100;
    const k = (n) => (n + h / 30) % 12, a = s * Math.min(l, 1 - l);
    const f = (n) => l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
    return [f(0) * 255, f(8) * 255, f(4) * 255];
  }
  function ruido(seed) {
    const H = (x, y) => (hash(x, y, seed) & 0xffff) / 65535, S = (t) => t * t * (3 - 2 * t);
    return (x, y) => {
      const xi = Math.floor(x), yi = Math.floor(y), xf = S(x - xi), yf = S(y - yi);
      const a = H(xi, yi), b = H(xi + 1, yi), c = H(xi, yi + 1), d = H(xi + 1, yi + 1);
      return a + (b - a) * xf + (c - a) * yf + (a - b - c + d) * xf * yf;
    };
  }
  let vinilo = null;
  function prepararVinilo(P) {
    const n1 = ruido(11), n2 = ruido(29), n3 = ruido(47), M = new Float32Array(P * P), W = new Float32Array(P * P), G = new Float32Array(P * P);
    const fbm = (n, x, y, oct) => {
      let s = 0, a = 0.5, f = 1, t = 0;
      for (let o = 0; o < oct; o++) {
        s += a * n(x * f, y * f);
        t += a;
        a *= 0.5;
        f *= 2.03;
      }
      return s / t;
    };
    for (let y = 0; y < P; y++) {
      for (let x = 0; x < P; x++) {
        const i = y * P + x, u = x / P, v = y / P;
        M[i] = fbm(n1, u * 4.2, v * 4.2, 6); // la mancha («continentes») en tinta oscura
        W[i] = fbm(n2, u * 2.4, v * 2.4, 4); // zonas más desteñidas del papel
        G[i] = n3(x * 0.9, y * 0.9) - 0.5 + (Math.random() - 0.5) * 0.9; // grano
      }
    }
    // motas donde la tinta de las letras no agarró
    const motas = document.createElement("canvas");
    motas.width = motas.height = P;
    const gm = motas.getContext("2d");
    for (let k = 0; k < (P * P) / 260; k++) {
      gm.fillStyle = `rgba(0,0,0,${0.35 + Math.random() * 0.6})`;
      gm.beginPath();
      gm.arc(Math.random() * P, Math.random() * P, 0.4 + Math.random() * 1.3, 0, 7);
      gm.fill();
    }
    const capa = document.createElement("canvas");
    capa.width = capa.height = P;
    vinilo = { P, M, W, G, motas, capa };
  }
  // Texto letra a letra sobre un arco (sentido horario), repartido para llenarlo; si no cabe, encoge la letra.
  function textoEnArco(g, txt, cx, cy, r, desde, hasta, tam) {
    let letras = [...txt], anchos, total;
    for (;;) {
      g.font = `${Math.round(tam)}px ${SERIF}`;
      anchos = letras.map((ch) => g.measureText(ch).width);
      total = anchos.reduce((a, b) => a + b, 0);
      if (total <= (hasta - desde) * r * 0.98 || tam < 9) break;
      tam *= 0.92;
    }
    const extra = Math.max(0, ((hasta - desde) * r - total) / Math.max(1, letras.length - 1));
    let a = desde;
    g.textAlign = "center";
    g.textBaseline = "middle";
    letras.forEach((ch, k) => {
      const m = a + anchos[k] / 2 / r;
      if (m > hasta) return;
      g.save();
      g.translate(cx + Math.cos(m) * r, cy + Math.sin(m) * r);
      g.rotate(m + Math.PI / 2);
      g.fillText(ch, 0, 0);
      g.restore();
      a += (anchos[k] + extra) / r;
    });
  }
  // Escribe centrado y, si no cabe en `ancho`, encoge la letra (y como último recurso corta con «…»).
  function centrado(g, t, x, y, tam, ancho, estilo = "") {
    let s = String(t || "");
    for (let k = 0; k < 8; k++) {
      g.font = `${estilo} ${Math.round(tam)}px ${SERIF}`;
      if (g.measureText(s).width <= ancho) break;
      tam *= 0.9;
    }
    while (s.length > 2 && g.measureText(s).width > ancho) s = s.slice(0, -2) + "…";
    g.fillText(s, x, y);
  }
  // Pintar el disco cuesta (unos 60 ms: la etiqueta punto a punto, a 896 px): los avisos seguidos se juntan en uno
  // por cuadro de pantalla.
  let discoPedido = 0;
  function pintarDisco() {
    if (!discoPedido) discoPedido = requestAnimationFrame(() => { discoPedido = 0; pintarDiscoAhora(); });
  }
  function pintarDiscoAhora() {
    const c = $("disc"), g = c.getContext("2d"), P = c.width, dx = DC[0] * P, dy = DC[1] * P, R = DR * P;
    if (!vinilo || vinilo.P !== P) prepararVinilo(P);
    const { M, W, G, motas, capa } = vinilo;
    const h = tonoVisto != null ? tonoVisto : tonoDe(PAL.a), sk = enGris() ? 0.18 : fuerte ? 1.25 : 1;
    const papel = hslRgb(h, Math.min(100, 36 * sk), fuerte ? 36 : 42), tinta = hslRgb(h, 30 * sk, 7), aro = hslRgb(h, 24 * sk, 8), destenido = [214, 206, 186];
    const crema = "#efe7d0", Rin = R * 0.79;
    // 1) fondo: el tono de la portada con la mancha en trama de puntos (45°); el aro oscuro, con el borde también en trama
    const img = g.createImageData(P, P), d = img.data, celda = (4.2 * P) / 896, cs = Math.SQRT1_2;
    for (let y = 0; y < P; y++) {
      for (let x = 0; x < P; x++) {
        const i = y * P + x, rr = Math.hypot(x - dx, y - dy);
        if (rr > R + 1) continue;
        const borde = Math.min(1, Math.max(0, (rr - Rin * 0.93) / (Rin * 0.1) + (M[i] - 0.5) * 1.6));
        let mancha;
        if (lumPortada) {
          // la portada, impresa: lo oscuro en tinta; un poco del ruido del papel para que no quede perfecta
          const pn = lumPortada.n, cu = Math.min(pn - 1, Math.max(0, (((x - dx) / (2 * Rin) + 0.5) * pn) | 0)), cv = Math.min(pn - 1, Math.max(0, (((y - dy) / (2 * Rin) + 0.5) * pn) | 0));
          mancha = Math.min(1, Math.max(0, (0.92 - lumPortada.L[cv * pn + cu]) * 1.15 + (M[i] - 0.5) * 0.25));
        } else mancha = Math.min(1, Math.max(0, (M[i] - 0.5) / 0.06));
        const cob = Math.max(borde, mancha);
        const u = (x * cs + y * cs) / celda, v = (-x * cs + y * cs) / celda, fu = u - Math.floor(u) - 0.5, fv = v - Math.floor(v) - 0.5;
        const dist = Math.hypot(fu, fv) * celda, rad = Math.sqrt(cob) * celda * 0.72;
        let k = Math.min(1, Math.max(0, rad - dist + 0.5));
        if (cob > 0.97) k = 1;
        if (cob < 0.03) k = 0;
        const base = rr > Rin ? aro : tinta, o = i * 4, vari = 1 + (M[i] - 0.5) * 0.8 + (W[i] - 0.5) * 0.3;
        for (let ch = 0; ch < 3; ch++) d[o + ch] = papel[ch] * vari * (1 - k) + base[ch] * k;
        d[o + 3] = 255 * Math.min(1, Math.max(0, R + 0.5 - rr));
      }
    }
    g.putImageData(img, 0, 0);
    // 2) lo impreso, en una capa aparte para gastarle la tinta
    const t = capa.getContext("2d");
    t.clearRect(0, 0, P, P);
    t.fillStyle = crema;
    t.strokeStyle = crema;
    const a = externa ? null : albumVisto(), m = a && a.muestra;
    const artista = externa ? $("artista").textContent : a ? a.artista : "";
    const titulo = externa ? $("titulo").textContent : a ? a.album : "";
    const fmt = m ? `${nombreFormato(m)}${m.frecuencia ? ` ${+(m.frecuencia / 1000).toFixed(1)} kHz` : ""}${m.bits ? ` ${m.bits} bit` : ""}` : "stream";
    const codigo = a ? (a.album.replace(/[^A-Za-z0-9]/g, "").slice(0, 3).toUpperCase() || "ACR") + "-" + ((hashTexto(a.clave) % 9000) + 1000) : "UPNP";
    if (a || externa) {
      const min = a ? Math.max(1, Math.round(a.duracion / 60)) : 0;
      textoEnArco(t, `written by ${artista}, produced by ${artista}, mastered from ${fmt}. ${codigo}.${a ? ` Program ${min} minutes approx.` : ""} NO GODS, NO MASTERS, NO PATENTS, NO LANDLORDS, ONLY COMMONS.`,
        dx, dy, R * 0.895, -Math.PI / 2 + 0.42, Math.PI * 1.5 - 0.42, R * 0.056);
      t.textAlign = "center";
      t.textBaseline = "alphabetic";
      centrado(t, titulo, dx, dy - R * 0.43, R * 0.23, R * 1.25);
      centrado(t, artista, dx, dy - R * 0.25, R * 0.12, R * 1.35);
      if (a) centrado(t, `- ${a.pistas.length} ${a.pistas.length === 1 ? "TRACK" : "TRACKS"} · ${Math.floor(a.duracion / 60)}:${pad(Math.round(a.duracion % 60))} -`, dx, dy - R * 0.15, R * 0.06, R * 1.2, "italic");
    }
    // (la raya negra que separaba el centro ya no se pinta: ahí va el anillo prensado en relieve, en pintarEncima)
    // izquierda: recuadro con el formato y sello circular; derecha: la A en un círculo y el nombre del programa
    const fx = dx - R * 0.6, fy = dy - R * 0.04;
    t.lineWidth = (1.6 * P) / 896;
    t.textAlign = "center";
    t.textBaseline = "alphabetic";
    t.strokeRect(fx - R * 0.11, fy - R * 0.06, R * 0.22, R * 0.085);
    centrado(t, m ? nombreFormato(m) : "UPNP", fx, fy, R * 0.055, R * 0.19, "bold");
    t.beginPath();
    t.arc(fx, fy + R * 0.1, R * 0.045, 0, 7);
    t.stroke();
    t.font = `bold ${Math.round(R * 0.04)}px ${SERIF}`;
    t.fillText("LC", fx, fy + R * 0.115);
    // el nombre del programa, con la primera A como la A del anarquismo (en su círculo, la A sale por arriba y el
    // travesaño por los lados)
    {
      const fs = Math.round(R * 0.052), cx0 = dx + R * 0.58, yb = dy - R * 0.06 + fs * 0.35;
      t.font = `${fs}px ${SERIF}`;
      const resto = "CRACIA", wr = t.measureText(resto).width, r = fs * 0.4, hueco = fs * 0.12;
      const x0 = cx0 - (2 * r + hueco + wr) / 2, cx = x0 + r, cy = yb - fs * 0.34;
      t.lineWidth = fs * 0.075;
      t.lineCap = "square";
      t.beginPath();
      t.arc(cx, cy, r, 0, 7);
      t.stroke();
      t.beginPath();
      t.moveTo(cx - r * 0.66, cy + r * 0.78);
      t.lineTo(cx, cy - r * 1.3);
      t.lineTo(cx + r * 0.66, cy + r * 0.78);
      t.moveTo(cx - r * 1.2, cy + r * 0.14);
      t.lineTo(cx + r * 1.2, cy + r * 0.14);
      t.stroke();
      t.textAlign = "left";
      t.fillText(resto, x0 + 2 * r + hueco, yb);
      t.textAlign = "center";
    }
    // abajo: las pistas en cursiva (la que suena entera, las demás algo apagadas); con muchas, la letra baja
    if (a) {
      const iS = iSonando(a), n = a.pistas.length, cab = Math.min(n, 22), paso = Math.min(R * 0.057, (R * 0.58) / cab);
      a.pistas.slice(0, cab).forEach((p, i) => {
        const y = dy + R * 0.17 + i * paso, ancho = 2 * Math.sqrt(Math.max(0, Rin * Rin - (y - dy + paso) ** 2)) * 0.86;
        t.globalAlpha = i === iS ? 1 : 0.8;
        const txt = i === cab - 1 && n > cab ? `… ${n - cab + 1} más` : `${p.numero ?? i + 1}. ${p.titulo}`;
        centrado(t, txt, dx, y, Math.min(R * 0.05, paso * 0.88), ancho, "italic");
      });
      t.globalAlpha = 1;
    }
    // tinta gastada: motas que se comen parte de lo impreso
    t.globalCompositeOperation = "destination-out";
    t.drawImage(motas, 0, 0);
    t.globalCompositeOperation = "source-over";
    g.save();
    g.beginPath();
    g.arc(dx, dy, R, 0, 7);
    g.clip();
    g.globalAlpha = 0.93;
    g.drawImage(capa, 0, 0);
    g.restore();
    // 3) papel deslavado: cuanto más clara la zona, más se destiñe (la tinta oscura aguanta); algo de grano
    const img2 = g.getImageData(0, 0, P, P), e = img2.data;
    for (let i = 0, o = 0; i < P * P; i++, o += 4) {
      if (!e[o + 3]) continue;
      const lum = (e[o] + e[o + 1] + e[o + 2]) / 765, gris = lum * 255;
      const w = (0.07 + Math.max(0, W[i] - 0.4)) * (0.25 + 0.75 * Math.min(1, lum * 2.2)), gr = G[i] * 15;
      for (let ch = 0; ch < 3; ch++) {
        const v = e[o + ch] + (gris - e[o + ch]) * 0.18;
        e[o + ch] = v + (destenido[ch] - v) * w + gr;
      }
    }
    g.putImageData(img2, 0, 0);
    // rozaduras circulares, muy tenues
    g.save();
    g.beginPath();
    g.arc(dx, dy, R, 0, 7);
    g.clip();
    g.lineWidth = 1;
    for (let k = 0; k < 14; k++) {
      const r = R * (0.35 + (hash(k, 3, 91) % 600) / 1000), a0 = (hash(k, 4, 91) % 628) / 100;
      g.strokeStyle = `rgba(230,222,200,${0.04 + (hash(k, 5, 91) % 60) / 1000})`;
      g.beginPath();
      g.arc(dx, dy, r, a0, a0 + 0.4 + (hash(k, 6, 91) % 120) / 100);
      g.stroke();
    }
    g.restore();
    // 4) el agujero del eje: transparente, deja ver lo que hay detrás (antes era un círculo blanco)
    g.globalCompositeOperation = "destination-out";
    g.beginPath();
    g.arc(dx, dy, R * 0.05, 0, 7);
    g.fill();
    g.globalCompositeOperation = "source-over";
  }
  // Encima del disco (capa que NO gira): el relieve del centro, el anillo prensado alrededor del agujero como en los
  // vinilos de verdad. Va aquí y no en el disco para que la luz se quede quieta (arriba a la izquierda) mientras la
  // etiqueta gira debajo: un lomo fino con filo claro hacia la luz y sombra al otro lado, la meseta de dentro apenas
  // más clara y el borde del agujero hundido. (El anillo de volumen y el arco de avance se quitaron hace tiempo.)
  function pintarEncima() {
    const P = go.canvas.width, dx = DC[0] * P, dy = DC[1] * P, R = DR * P, u = P / 448;
    go.clearRect(0, 0, P, P);
    const rA = R * 0.3, rH = R * 0.05, LUZ = Math.PI * 1.25; // la luz, arriba a la izquierda
    // Un aro que brilla según mira a la luz: se pinta por tramos, cada uno con la fuerza de cos(ángulo − luz),
    // así el brillo se apaga poco a poco alrededor en vez de ser una raya igual por todas partes.
    const aro = (r, ancho, rgb, fuerza, haciaLuz, borroso, dxy = 0) => {
      go.filter = borroso ? `blur(${borroso}px)` : "none";
      go.lineWidth = ancho;
      const N = 48;
      for (let k = 0; k < N; k++) {
        const a0 = (k / N) * Math.PI * 2, a1 = ((k + 1.15) / N) * Math.PI * 2;
        const c = Math.cos((a0 + a1) / 2 - LUZ) * (haciaLuz ? 1 : -1);
        if (c <= 0) continue;
        go.strokeStyle = `rgba(${rgb},${(fuerza * c ** 1.6).toFixed(3)})`;
        go.beginPath();
        go.arc(dx + dxy, dy + dxy, r, a0, a1);
        go.stroke();
      }
    };
    go.save();
    // el lomo del anillo prensado: brillo fino y algo difuso hacia la luz, sombra suave en el lado contrario
    aro(rA, 2 * u, "255,250,238", 0.32, true, 0.9 * u);
    aro(rA, 0.7 * u, "255,250,238", 0.55, true, 0);
    aro(rA + 0.9 * u, 1.8 * u, "0,0,0", 0.32, false, 1 * u);
    // el borde del agujero, apenas hundido: sombra del lado de la luz, brillo enfrente
    aro(rH + 0.9 * u, 1.3 * u, "0,0,0", 0.3, true, 0.6 * u);
    aro(rH + 0.9 * u, 1 * u, "255,250,238", 0.18, false, 0.5 * u);
    go.restore();
  }

  function fitArt() {
    const h = $("artbox").clientHeight;
    if (h) $("artscale").style.transform = `scale(${h / 448})`;
  }
  new ResizeObserver(fitArt).observe($("artbox"));
  {
    const k = $("kaiju"), caja = $("kaijuBox");
    caja.style.left = AX + "px";
    caja.style.top = AY + "px";
    caja.style.setProperty("--ks", KS);
    k.innerHTML = ART.map((l, r) => [...l].map((ch) => (ch === " " ? "<span> </span>" :
      `<span data-r="${r}" class="${ch === "@" ? "e" : "`',\";".includes(ch) ? "m" : ""}">${esc(ch)}</span>`)).join("")).join("\n");
    // La fila va por CSSOM (la CSP bloquea style="" en el HTML).
    for (const s of k.querySelectorAll("span[data-r]")) s.style.setProperty("--r", s.dataset.r);
    const pe = document.createElement("div");
    pe.className = "pecho";
    pe.textContent = PECHO;
    k.appendChild(pe);
    // centrado en su sitio (el ancho útil son 28 de sus 33 columnas: la última línea trae espacios de más)
    const colocar = () => {
      const ancho = (pe.offsetWidth * 28) / 33, alto = pe.offsetHeight;
      pe.style.setProperty("--px", PECHO_COL * 12 - ancho / 2 + "px");
      pe.style.setProperty("--py", PECHO_FILA * 23 - alto / 2 + "px");
    };
    colocar();
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(colocar);
  }
  let rugidoHasta = 0;
  function animar(clase, ms) {
    const k = $("kaiju");
    k.classList.remove("roar", "nod");
    void k.offsetWidth;
    k.classList.add(clase);
    setTimeout(() => k.classList.remove(clase), ms);
  }
  const rugir = () => {
    const ahora = performance.now();
    if (ahora < rugidoHasta) return;
    rugidoHasta = ahora + 5000;
    animar("roar", 750);
  };
  const asentir = () => animar("nod", 550);

  // Fondo de la pantalla (shader WebGL): el espacio, ominoso, en trama de 4 tonos oscuros del tono de la portada,
  // como un juego viejo: la franja de la Vía Láctea con nubes rayadas y grietas de polvo, muchas estrellas tenues
  // y un planeta gigante y negro asomando por abajo, del que solo se ve el borde iluminado por un sol apagado que
  // late muy despacio detrás del horizonte. Todo ondula por líneas como los fondos de EarthBound. La música aviva
  // un poco ese sol (sustituye al brillo del borde de la pantalla que seguía al volumen).
  const cielo = $("sky"), gl = cielo.getContext("webgl", { antialias: false });
  let cieloProg = null, cieloU = {}, calor = 0, calorVisto = 0, tonosDe = null, tonos = null;
  const SKY_FS = `precision mediump float;
uniform vec2 uRes; uniform float uT, uHeat; uniform vec3 uC1, uC2, uC3;
float h21(vec2 p){ p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float vn(vec2 p){ vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
  return mix(mix(h21(i), h21(i + vec2(1., 0.)), f.x), mix(h21(i + vec2(0., 1.)), h21(i + vec2(1., 1.)), f.x), f.y); }
float fbm(vec2 p){ float s = 0., a = .5; for (int o = 0; o < 5; o++) { s += a * vn(p); p = p * 2.03 + 17.1; a *= .5; } return s; }
float bayer2(vec2 a){ a = floor(a); return fract(a.x / 2. + a.y * a.y * .75); }
float bayer4(vec2 a){ return bayer2(.5 * a) * .25 + bayer2(a); }
mat2 giro(float a){ float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }
void main(){
  float t = uT, v = 0., vivo = 0.;
  // distorsión a lo EarthBound: cada línea ondula, pares e impares en sentido contrario; el alto respira
  vec2 px = gl_FragCoord.xy; float fila = floor(px.y), par = mod(fila, 2.) < 1. ? 1. : -1.;
  px.x += sin(fila * .085 + t * 1.1) * 2.2 + sin(fila * .021 - t * .5) * 1.8 + par * sin(t * .7 + fila * .04) * 1.3;
  px.y += sin(px.y * .045 + t * .6) * 1.6;
  vec2 uv = px / uRes, q = px / uRes.y;
  // la Vía Láctea: una franja diagonal de nubes rayadas con grietas de polvo oscuro
  vec2 dg = giro(.42) * q;
  float franja = exp(-pow((dg.y - .52) / .2, 2.));
  float nube = fbm(vec2(dg.x * 1.6 + t * .006, dg.y * 7.));
  float trazos = pow(abs(sin((dg.y + fbm(dg * vec2(2., 9.)) * .08) * 140.)), 6.);
  float grieta = smoothstep(.5, .7, fbm(vec2(dg.x * 2.4, dg.y * 10.) + 5.)) * franja;
  v += (smoothstep(.38, .72, nube) * (.3 + .4 * trazos) * (.3 + 1.1 * franja)) * (1. - grieta * .9);
  vivo += smoothstep(.68, .8, fbm(vec2(dg.x * 2.2 - t * .008, dg.y * 11.) + 3.3)) * franja * .9;
  // estrellas: muchas y tenues, más dentro de la franja; alguna algo mayor
  vec2 ce = floor(px * .5); float e = h21(ce), tw = .75 + .25 * sin(t * (.6 + e * 2.) + e * 70.);
  float umbral = .992 - franja * .012;
  if (e > umbral) v += (.42 + .45 * step(.9985, e)) * tw;
  // un planeta gigante y negro asomando por abajo: tapa el cielo y solo se ve su borde iluminado
  vec2 pc = vec2(uRes.x * .56, -uRes.y * 1.02); float pr = uRes.y * 1.34, dp = length(px - pc);
  vec2 nrm = (px - pc) / dp; vec2 luz = normalize(vec2(-.55, .83));
  float lado = max(0., dot(nrm, luz));
  float atm = exp(-max(0., dp - pr) / (uRes.y * .035)) * pow(lado, 2.) * (.75 + .15 * sin(t * .4));
  // un sol apagado detrás del horizonte, a la izquierda, que late muy despacio
  vec2 sol = pc + luz * pr; float ds = length(px - sol);
  float late = .7 + .3 * sin(t * .55) * sin(t * .23);
  atm += exp(-ds / (uRes.y * .09)) * .7 * late * (.8 + .4 * uHeat);
  if (dp < pr) {
    // dentro: negro, con bandas apenas insinuadas y el terminador
    float bandas = fbm(vec2(nrm.x * 6., dp / uRes.y * 14. + t * .01));
    v = smoothstep(.62, .8, bandas) * .18 * smoothstep(pr * .9, pr, dp) * lado;
    v += smoothstep(pr - 1.5, pr, dp) * pow(lado, 1.5) * .9;  // el borde, una línea fina
    vivo = 0.;
  } else v += atm;
  // bordes de la pantalla algo más oscuros
  v *= .7 + .3 * smoothstep(.0, .25, uv.y) * smoothstep(1., .75, uv.y);
  // trama de 4 tonos oscuros del color de la portada
  float b = bayer4(px);
  float nivel = clamp(floor(v * 3.2 + b - .1), 0., 3.);
  vec3 col = nivel < .5 ? vec3(.008, .008, .01) : nivel < 1.5 ? uC1 : nivel < 2.5 ? uC2 : uC3;
  if (vivo + b * .45 > .85 && nivel < 2.5) col = uC2 + (uC3 - uC2) * step(1.05, vivo + b * .45);
  gl_FragColor = vec4(col, 1.);
}`;
  function prepararCielo() {
    if (!gl) return;
    const sh = (tipo, src) => {
      const s = gl.createShader(tipo);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
      return s;
    };
    cieloProg = gl.createProgram();
    gl.attachShader(cieloProg, sh(gl.VERTEX_SHADER, "attribute vec2 p; void main(){ gl_Position = vec4(p, 0., 1.); }"));
    gl.attachShader(cieloProg, sh(gl.FRAGMENT_SHADER, SKY_FS));
    gl.linkProgram(cieloProg);
    gl.useProgram(cieloProg);
    const b = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, b);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const a = gl.getAttribLocation(cieloProg, "p");
    gl.enableVertexAttribArray(a);
    gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
    for (const u of ["uRes", "uT", "uHeat", "uC1", "uC2", "uC3"]) cieloU[u] = gl.getUniformLocation(cieloProg, u);
  }
  function medirCielo() {
    // a 1/3: cada punto de la trama mide 3 px de pantalla
    cielo.width = Math.max(1, Math.round(cielo.clientWidth / 3));
    cielo.height = Math.max(1, Math.round(cielo.clientHeight / 3));
    if (gl) gl.viewport(0, 0, cielo.width, cielo.height);
  }
  function pintarCielo(ahora) {
    if (!gl || !cieloProg) return;
    // tonos: siempre oscuros, del matiz de la portada (casi grises si la portada es en blanco y negro)
    const h = tonoVisto != null ? tonoVisto : tonoDe(PAL.a), gris = enGris(), firma = `${h}|${gris}`;
    if (firma !== tonosDe) {
      tonosDe = firma;
      const s = gris ? 0.15 : 1;
      tonos = [hslRgb(h, 30 * s, 6), hslRgb(h, 40 * s, 12), hslRgb(h, 55 * s, 22)].map((c) => c.map((x) => x / 255));
    }
    calorVisto += ((estadoRepro === "reproduciendo" ? calor : 0) - calorVisto) * 0.15;
    gl.uniform2f(cieloU.uRes, cielo.width, cielo.height);
    gl.uniform1f(cieloU.uT, still ? 0 : (ahora / 1000) % 1000);
    gl.uniform1f(cieloU.uHeat, calorVisto);
    gl.uniform3f(cieloU.uC1, ...tonos[0]);
    gl.uniform3f(cieloU.uC2, ...tonos[1]);
    gl.uniform3f(cieloU.uC3, ...tonos[2]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  try {
    prepararCielo();
  } catch (e) {
    console.warn("cielo:", e);
    cieloProg = null;
  }
  new ResizeObserver(medirCielo).observe(cielo);

  // ================================================================ medidor L/R y recorrido

  const dB = (a) => (a > 1e-5 ? 20 * Math.log10(a) : -100);
  const pos = (db) => Math.max(0, Math.min(1, (db + 60) / 60)) ** 2;     // -60..0 dB, con más sitio arriba
  const despos = (f) => 60 * Math.sqrt(f) - 60;
  const au = { pk: [0, 0], rms: [0, 0], hold: [-100, -100], holdAt: [0, 0], flick: [0, 0, 0, 0], flickAt: 0 };
  let lv = [0, 0], clipHasta = 0;
  let segundos = new Map();   // segundo de la pista -> { v, clip }

  const posActual = () => {
    if (estadoRepro !== "reproduciendo") return posBase;
    return Math.min(durActual || Infinity, posBase + (performance.now() - posT) / 1000);
  };

  // Niveles de lo que se entrega al DAC: pico y RMS desde la lectura anterior.
  let leyendo = false;
  async function leerNiveles() {
    if (leyendo || estadoRepro !== "reproduciendo") return;
    leyendo = true;
    try {
      recibir(await invoke("niveles"));
    } catch (_) { /* motor ocupado: ya llegará */ }
    leyendo = false;
  }
  window.mientrasVisible(leerNiveles, 60);

  function recibir(n) {
    if (!Array.isArray(n)) return;
    const ahora = performance.now();
    const pk = [n[0], n[1]], rm = [n[2], n[3]];
    let clip = false;
    for (let c = 0; c < 2; c++) {
      const p = Math.max(0, Math.min(1.5, pk[c] || 0)), r = Math.max(0, Math.min(1.5, rm[c] || 0));
      au.pk[c] = p >= au.pk[c] ? p : au.pk[c] + (p - au.pk[c]) * 0.35;
      au.rms[c] = r >= au.rms[c] ? au.rms[c] + (r - au.rms[c]) * 0.6 : au.rms[c] + (r - au.rms[c]) * 0.25;
      const d = dB(au.pk[c]);
      if (d >= au.hold[c]) {
        au.hold[c] = d;
        au.holdAt[c] = ahora;
      }
      if (p >= 0.99995) clip = true;
    }
    const s = Math.floor(posActual());
    const prev = segundos.get(s) || { v: 0, clip: false };
    const v = pos(dB(Math.max(rm[0] || 0, rm[1] || 0)));
    segundos.set(s, { v: Math.max(prev.v, v), clip: prev.clip || clip });
    if (clip) {
      clipHasta = ahora + 1500;
      rugir();
    }
  }
  // Sin sonido el medidor cae solo.
  function caer(dt, ahora) {
    for (let c = 0; c < 2; c++) {
      if (estadoRepro !== "reproduciendo") {
        au.pk[c] *= Math.pow(0.02, dt);
        au.rms[c] *= Math.pow(0.02, dt);
      }
      if (ahora - au.holdAt[c] > 1200) au.hold[c] = Math.max(-100, au.hold[c] - dt * 26);
    }
    if (!still && ahora - au.flickAt > 90) {
      au.flickAt = ahora;
      for (let k = 0; k < 4; k++) au.flick[k] = (Math.random() * 3) | 0;
    }
  }

  let PAL = {}, FS = 11;
  // Parado y con el medidor ya caído, el medidor y el recorrido no cambian: se pintan una vez y no en cada cuadro.
  let quietosPintados = false, parpadeoVisto = null;
  const nivelCaido = () => {
    for (let c = 0; c < 2; c++) if (pos(dB(au.pk[c])) > 0 || pos(dB(au.rms[c])) > 0 || pos(au.hold[c]) > 0) return false;
    return true;
  };
  const GA = {};
  const leerPaleta = () => {
    for (const k of ["a", "b", "ink", "dim", "off", "hot", "claw", "ok", "fringe"]) PAL[k] = css("--" + k);
    PAL.mid = css("--tan-mid");
    PAL.rule = css("--tan-hi");
    quietosPintados = false;
  };
  const colorZona = (db) => (db > -3 ? PAL.hot : db > -12 ? PAL.claw : PAL.a);
  function medirIndicadores() {
    quietosPintados = false;   // (cambiar el tamaño de un lienzo lo borra)
    FS = Math.round(parseFloat(getComputedStyle(win).fontSize) * 0.75);
    for (const id of ["cvFire", "cvSpine"]) {
      const c = $(id), d = Math.min(2, window.devicePixelRatio || 1), W = c.clientWidth, H = c.clientHeight;
      if (!W || !H) {
        delete GA[id];
        continue;
      }
      c.width = Math.round(W * d);
      c.height = Math.round(H * d);
      const g = c.getContext("2d");
      g.setTransform(d, 0, 0, d, 0, 0);
      GA[id] = { g, W, H };
    }
  }
  const R = (g, x, y, w, h) => g.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h));
  const anchoTexto = (t) => t.length * FS * 0.62;
  function cabe(puestos, a, b) {
    for (const [p, q] of puestos) if (a < q + 5 && b > p - 5) return false;
    puestos.push([a, b]);
    return true;
  }
  function rotulo(g, texto, x, y, color, alin = "center") {
    g.font = `${FS}px 'Roboto Mono', 'DejaVu Sans Mono', monospace`;
    g.textAlign = alin;
    g.textBaseline = "middle";
    g.fillStyle = color;
    g.fillText(texto, Math.round(x), Math.round(y));
  }

  // Nivel: L arriba y R abajo sobre una escala de dB. Núcleo macizo = RMS,
  // lengua rayada = pico, barra crema = pico reciente, muro = 0 dBFS.
  function pintarNivel(ahora) {
    const G = GA.cvFire;
    if (!G) return;
    const { g, W, H } = G;
    g.clearRect(0, 0, W, H);
    const x0 = FS + 6, paso = 7, n = Math.max(8, Math.floor((W - x0 - 18) / paso)), xw = x0 + n * paso, escalaH = FS + 4;
    const rh = Math.max(3, Math.floor(((H - escalaH) / 2 - 2) / 5)), fh = rh * 5;
    const clip = estadoRepro === "reproduciendo" && ahora < clipHasta;
    for (let c = 0; c < 2; c++) {
      const y0 = c ? H - fh - 1 : 1, pk = pos(dB(au.pk[c])) * n, rm = pos(dB(au.rms[c])) * n, hd = pos(au.hold[c]) * n;
      rotulo(g, c ? "R" : "L", x0 / 2 - 1, y0 + fh / 2, PAL.ink);
      for (let r = 0; r < 5; r++) {
        const y = y0 + r * rh, o = Math.abs(r - 2), f = au.flick[(c * 2 + r) % 4];
        const macizo = o === 0 ? rm : o === 1 ? rm - 1 - f : rm * 0.74 - f * 2, punta = o === 0 ? pk : o === 1 ? pk - 2 - f : rm - f;
        for (let k = 0; k < n; k++) {
          const x = x0 + k * paso, db = despos((k + 1) / n);
          if (k < macizo) {
            g.fillStyle = colorZona(db);
            R(g, x, y, paso - 2, rh);
          } else if (k < punta) {
            g.fillStyle = colorZona(db);
            const ralo = k >= punta - 2;
            for (let j = (k + r) % 2; j < rh; j += ralo ? 3 : 2) R(g, x + (ralo ? 1 : 0), y + j, paso - (ralo ? 4 : 2), 1);
          } else if (o === 0) {
            g.fillStyle = PAL.off;
            R(g, x, y + (rh >> 1) - 1, paso - 2, 2);
          }
        }
      }
      if (pk > 3 && !still) {
        g.fillStyle = PAL.ink;
        for (let s = 0; s < 2; s++) {
          const f = au.flick[(c + s * 2) % 4], k = Math.min(n - 1, Math.floor(pk) + 1 + f + s);
          R(g, x0 + k * paso + 1, y0 + ((f + s * 3 + c) % 5) * rh + 1, 2, 2);
        }
      }
      if (hd > 0.5) {
        g.fillStyle = PAL.ink;
        R(g, x0 + Math.min(n - 1, Math.floor(hd)) * paso + paso - 3, y0, 2, fh);
      }
      g.fillStyle = clip ? PAL.hot : PAL.dim;
      R(g, xw + 1, y0 - 1, clip ? 4 : 2, fh + 2);
      if (clip) for (let j = 0; j < fh; j += 2) R(g, xw + 7, y0 + j, 5 + (still ? 0 : Math.random() * 5), 1);
    }
    const ym = H / 2, puestos = [];
    for (const d of [0, -12, -24, -6, -36, -3, -48]) {
      const x = x0 + pos(d) * n * paso - 1, t = String(d), w = anchoTexto(t), xc = d === 0 ? Math.min(x + 2, W - w / 2 - 1) : x;
      g.fillStyle = d === 0 ? PAL.hot : PAL.rule;
      R(g, x, ym - escalaH / 2 + 1, 1, 2);
      R(g, x, ym + escalaH / 2 - 3, 1, 2);
      if (cabe(puestos, xc - w / 2, xc + w / 2)) rotulo(g, t, xc, ym, d === 0 ? PAL.hot : PAL.dim);
    }
  }

  // Recorrido «MS-DOS con el hilo grabado», en
  // el color de acento (o en blanco, Opciones › «Barra de avance en blanco»): la barra [████▒░░░] de MS-DOS y, por dentro de los bloques
  // llenos, el hilo vivo rayado en negro, que ondula con el nivel real de cada
  // segundo que ya sonó (medido al sonar) y se aplana en pausa. Las celdas
  // donde se llegó a 0 dBFS salen en rojo. Detrás del «]», el cursor parpadea.
  let barraBlanca = prefs.barraBlanca === true;
  let arrastreRec = null;   // arrastre del recorrido (más abajo)
  let vidaHilo = 0;         // 1 sonando; cae a 0 en pausa (el hilo se aplana)
  const CELDA = 6;
  // Geometría compartida por el dibujo y el arrastre.
  const geoRec = (W) => {
    const xa = 8, n = Math.max(8, Math.floor((W - xa - 20) / CELDA));
    return { xa, n, xb: xa + n * CELDA };
  };
  function nivelEn(t) {
    const a = segundos.get(Math.floor(t)), b = segundos.get(Math.floor(t) + 1);
    if (!a && !b) return -1;
    const va = a ? a.v : b.v, vb = b ? b.v : va, k = t - Math.floor(t);
    return va + (vb - va) * k;
  }
  function pintarRecorrido(t) {
    const G = GA.cvSpine;
    if (!G) return;
    const { g, W, H } = G;
    g.clearRect(0, 0, W, H);
    const { xa, n, xb } = geoRec(W);
    const d = durActual, vivo = estadoRepro !== "detenido" && d > 0, hecho = vivo ? Math.min(posActual(), d) : 0;
    const frac = vivo ? (arrastreRec ? arrastreRec.frac : hecho / d) : 0;
    const ahora = t / 1000;   // (el mismo instante con el que el bucle decide si hace falta repintar)
    vidaHilo = estadoRepro === "reproduciendo" ? Math.min(1, vidaHilo + 0.08) : Math.max(0, vidaHilo - 0.05);
    const tinta = barraBlanca ? "#f0f0f0" : PAL.a;
    const hb = Math.max(8, Math.round(H * 0.62)), y0 = Math.round((H - hb) / 2), lleno = frac * n;
    const corchete = (x, abre) => { g.fillStyle = tinta; R(g, x, y0 - 2, 1, hb + 4); R(g, abre ? x : x - 1, y0 - 2, 2, 1); R(g, abre ? x : x - 1, y0 + hb + 1, 2, 1); };
    corchete(xa - 5, true);
    g.beginPath();
    for (let k = 0; k < n; k++) {
      const x = xa + k * CELDA;
      if (vivo && k + 1 <= lleno) {
        let clip = false;
        for (let t = Math.floor((k / n) * d); t < Math.max(Math.ceil(((k + 1) / n) * d), Math.floor((k / n) * d) + 1); t++) { const s = segundos.get(t); if (s && s.clip) clip = true; }
        g.fillStyle = clip ? PAL.hot : tinta;
        R(g, x, y0, CELDA, hb);
      } else if (vivo && k < lleno) {
        g.fillStyle = tinta;
        for (let yy = y0; yy < y0 + hb; yy++) for (let xx = x + (yy & 1); xx < x + CELDA; xx += 2) R(g, xx, yy, 1, 1);
      } else {
        // lo que falta: la trama tenue, en un solo trazado (cientos de puntos)
        for (let yy = y0; yy < y0 + hb; yy += 2) for (let xx = x + ((yy >> 1) & 1) * 2; xx < x + CELDA; xx += 4) g.rect(xx, yy, 1, 1);
      }
    }
    g.fillStyle = tinta;
    g.globalAlpha = 0.3;
    g.fill();
    g.globalAlpha = 1;
    // el hilo, grabado en negro dentro de lo lleno
    const fx = xa + Math.floor(lleno) * CELDA;
    if (vivo && fx > xa) {
      const mid = y0 + Math.floor(hb / 2), amp = Math.floor(hb / 2) - 2, fase = still ? 0 : ahora * 4;
      const yEn = (x) => {
        const v = nivelEn(((x - xa) / (xb - xa)) * d);
        const nivel = v < 0 ? 0.3 : Math.min(1, v * 1.2);
        const cerca = Math.min(1, (fx - x) / 30 + 0.2);
        const y = mid + Math.round((Math.sin(x * 0.22 - fase) * (1 + nivel * (amp - 1)) + Math.sin(x * 0.05 + fase * 0.4) * 1.2) * vidaHilo * cerca);
        return Math.max(y0 + 1, Math.min(y0 + hb - 2, y));
      };
      g.fillStyle = "#000";
      let py = yEn(xa);
      for (let x = xa; x < fx; x++) { const y = yEn(x); R(g, x, Math.min(y, py), 1, Math.abs(y - py) + 1); py = y; }
    }
    corchete(xb + 4, false);
    if (still || ahora % 1 < 0.55) { g.fillStyle = tinta; R(g, xb + 8, y0 + hb - 2, 6, 2); }
  }
  // El recorrido se arrastra como un deslizador: el cabezal sigue al puntero,
  // el aviso dice a qué tiempo irá y la búsqueda se hace al soltar.
  const fracRecorrido = (e) => {
    const r = $("cvSpine").getBoundingClientRect(), { xa, xb } = geoRec(r.width);
    return Math.max(0, Math.min(0.999, (e.clientX - r.left - xa) / (xb - xa)));
  };
  const cvRec = $("cvSpine");
  cvRec.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || estadoRepro === "detenido" || !(durActual > 0)) return;
    arrastreRec = { frac: fracRecorrido(e), id: e.pointerId };
    try { cvRec.setPointerCapture(e.pointerId); } catch (_) { /* sin captura */ }
    cvRec.classList.add("arrastrando");
    avisar(`Ir a ${tiempo(arrastreRec.frac * durActual)} / ${tiempo(durActual)}`);
    e.preventDefault();
  });
  cvRec.addEventListener("pointermove", (e) => {
    if (!arrastreRec || e.pointerId !== arrastreRec.id) return;
    arrastreRec.frac = fracRecorrido(e);
    avisar(`Ir a ${tiempo(arrastreRec.frac * durActual)} / ${tiempo(durActual)}`);
  });
  const soltarRec = (e, cancelar) => {
    if (!arrastreRec || e.pointerId !== arrastreRec.id) return;
    const frac = arrastreRec.frac;
    arrastreRec = null;
    cvRec.classList.remove("arrastrando");
    if (cancelar) return;
    const barra = $("barra");
    barra.value = String(Math.round(frac * 1000));
    barra.dispatchEvent(new Event("change"));
    posBase = frac * durActual;
    posT = performance.now();
    avisar(`Ir a ${tiempo(frac * durActual)}`);
  };
  cvRec.addEventListener("pointerup", (e) => soltarRec(e, false));
  cvRec.addEventListener("pointercancel", (e) => soltarRec(e, true));

  // Lectura: el pico reciente en dB, o el aviso si llega a 0 dBFS.
  const fdb = (d) => (d <= -59.5 ? "-inf" : d > -0.05 ? "0.0" : d.toFixed(1));
  let lecturaVista = "";
  function pintarLectura(ahora) {
    const suena = estadoRepro === "reproduciendo", arriba = Math.max(au.hold[0], au.hold[1]);
    const html = suena && (ahora < clipHasta || arriba > -0.05)
      ? `<span class="bad">0 dBFS</span>`
      : `<span class="${suena && arriba > -1.5 ? "warn" : ""}">${fdb(arriba)}</span> <small>dB</small>`;
    if (html !== lecturaVista) {
      lecturaVista = html;
      $("rdFire").innerHTML = html;
    }
  }

  // ---------- bucles: rápido (medidor, recorrido, cielo) y lento (disco) ----------

  // Oculta o minimizada, los dos bucles se paran del todo (WebView2 a veces sigue dando cuadros) y vuelven
  // a arrancar con «ventana-visible».
  let ultimo = performance.now(), ultimaLectura = 0, cuadroVivo = true;
  function cuadro(ahora) {
    if (!window.ventanaVisible()) { cuadroVivo = false; return; }
    requestAnimationFrame(cuadro);
    if (ahora - ultimo < (still ? 250 : 40)) return;
    const dt = Math.min(0.3, (ahora - ultimo) / 1000);
    ultimo = ahora;
    caer(dt, ahora);
    // Parado: solo hace falta repintar cuando parpadea el cursor del recorrido (o al arrastrarlo).
    const parado = estadoRepro === "detenido" && !arrastreRec && nivelCaido();
    const parpadeo = still || (ahora / 1000) % 1 < 0.55;
    if (!parado || !quietosPintados || parpadeo !== parpadeoVisto) {
      pintarNivel(ahora);
      pintarRecorrido(ahora);
      quietosPintados = parado;
      parpadeoVisto = parpadeo;
    }
    pintarCielo(ahora);
    if (ahora - ultimaLectura > 240) {
      ultimaLectura = ahora;
      pintarLectura(ahora);
    }
  }
  // ---------- giro del disco ----------
  // Mientras suena gira a las rpm de Opciones; en pausa o parado se queda donde esté.
  // Al arrastrar la barra de avance, gira adelante o atrás lo que giraría sonando ese
  // trozo de pista (soltarlo quieto = disco quieto, como sujetar el vinilo).
  // Si el arrastre es muy rápido, el disco lo alcanza a 40° por cuadro como mucho
  // (más rápido parecería girar al revés) y el atraso de más de dos vueltas se descarta.
  let giroRpm = prefs.rpm >= 0 && prefs.rpm <= 78 ? Number(prefs.rpm) : 12;
  let angMeta = 0, angDisco = 0, angPintado = NaN, fracGiro = null, ultimoGiro = performance.now();
  let giroVivo = true;
  function girarDisco(ahora) {
    if (!window.ventanaVisible()) { giroVivo = false; return; }
    requestAnimationFrame(girarDisco);
    const dt = Math.min(0.25, (ahora - ultimoGiro) / 1000), vel = giroRpm * 6; // grados por segundo
    ultimoGiro = ahora;
    if (still) return;
    if (arrastreRec) {
      if (fracGiro != null && durActual > 0) angMeta += (arrastreRec.frac - fracGiro) * durActual * vel;
      fracGiro = arrastreRec.frac;
    } else {
      fracGiro = null;
      if (estadoRepro === "reproduciendo") angMeta += dt * vel;
    }
    let d = angMeta - angDisco;
    if (Math.abs(d) > 720) {
      const salto = Math.sign(d) * Math.floor((Math.abs(d) - 360) / 360) * 360;
      angDisco += salto;
      d -= salto;
    }
    angDisco += Math.max(-40, Math.min(40, d));
    // los dos en la misma vuelta para que los números no crezcan sin fin
    const resto = angMeta - angDisco;
    angDisco %= 360;
    angMeta = angDisco + resto;
    if (Math.abs(angDisco - angPintado) < 0.01) return;
    angPintado = angDisco;
    $("disc").style.transform = `rotate(${angDisco.toFixed(2)}deg)`;
  }
  requestAnimationFrame(girarDisco);
  window.addEventListener("ventana-visible", () => {
    const ahora = performance.now();
    if (!cuadroVivo) { cuadroVivo = true; ultimo = ahora; requestAnimationFrame(cuadro); }
    if (!giroVivo) { giroVivo = true; ultimoGiro = ahora; requestAnimationFrame(girarDisco); }
  });
  function velocidadDisco(v, guardar) {
    let n = Math.round(Number(v) * 10) / 10;
    if (!(n >= 0)) n = 12;
    n = Math.min(78, n);
    giroRpm = n;
    $("disco-rpm").value = n;
    if (document.activeElement !== $("disco-rpm-n")) $("disco-rpm-n").value = n;
    if (guardar) {
      prefs.rpm = n;
      guardarPrefs();
    }
  }
  $("disco-rpm").addEventListener("input", (e) => {
    velocidadDisco(e.target.value, true);
    $("disco-rpm-n").value = giroRpm;
  });
  $("disco-rpm-n").addEventListener("input", (e) => { if (e.target.value !== "") velocidadDisco(e.target.value, true); });
  $("disco-rpm-n").addEventListener("change", (e) => {
    velocidadDisco(e.target.value === "" ? giroRpm : e.target.value, true);
    e.target.value = giroRpm;
  });
  velocidadDisco(giroRpm, false);

  window.mientrasVisible(() => {
    lv = [pos(dB(au.pk[0])), pos(dB(au.pk[1]))];
    const arriba = Math.max(lv[0], lv[1]);
    // la música aviva un poco el fondo (antes iluminaba el borde de la pantalla)
    calor = arriba;
    if (vistaActual !== "ahora") return;
    $("artbox").style.setProperty("--lvl", arriba.toFixed(2));
  }, 140);

  // ================================================================ color, paleta y tamaño del texto

  const TEMAS = ["CENIZA", "AZUL", "LUNA", "LLUVIA", "FLOR", "ST3"];
  const NOMBRE_TEMA = { CENIZA: "Ceniza", AZUL: "Azul", LUNA: "Luna", LLUVIA: "Lluvia", FLOR: "Flor", ST3: "ST3" };
  let tema = TEMAS.includes(prefs.tema) ? prefs.tema : "CENIZA";
  // Ceniza (o una portada en blanco y negro): disco y cielo casi sin color, en grises cálidos.
  const enGris = () => (portadaGris && modoColor === "portada") || (tonoVisto == null && tema === "CENIZA");
  let modoColor = ["portada", "libre", "tema"].includes(prefs.color) ? prefs.color : "portada";
  let tonoLibre = prefs.tono >= 0 && prefs.tono < 360 ? Number(prefs.tono) : 28;
  let tonoVisto = null, temporizadorTono = 0;
  // Con la portada: solo colores fuertes y oscuros (nada de pasteles). Sin marcar, como siempre.
  let fuerte = prefs.fuerte === true;

  // Tono dominante de la portada: el de más peso (saturación × brillo).
  // Portada en blanco y negro (o casi): si muy pocos puntos tienen color de verdad, no se inventa un tono
  // a partir de ellos (salían rosas y verdes agua, pastel); la interfaz va en grises algo cálidos.
  let portadaGris = false;
  function tonoPortada() {
    portadaGris = false;
    if (!portadaReal) return null;
    const n = lienzoPortada.width;
    const d = gPortada.getImageData(0, 0, n, n).data;
    // Dos recuentos a la vez: el normal (saturación × brillo²) y el de «fuertes» (saturación³ × brillo, solo
    // colores intensos). Si la portada no tiene colores intensos (un rosa claro, por ejemplo) se usa el normal;
    // antes salía «sin tono» y la interfaz caía a los colores del tema (el verde de ST3).
    const H = () => ({ w: new Float32Array(24), sx: new Float32Array(24), sy: new Float32Array(24), t: 0 });
    const nor = H(), fue = H();
    const sumar = (o, h, wt) => {
      const k = (h / 15) | 0;
      o.w[k] += wt;
      o.sx[k] += Math.cos((h * Math.PI) / 180) * wt;
      o.sy[k] += Math.sin((h * Math.PI) / 180) * wt;
      o.t++;
    };
    let conColor = 0;
    for (let i = 0; i < d.length; i += 4) {
      const r = d[i], g = d[i + 1], b = d[i + 2], mx = Math.max(r, g, b), mn = Math.min(r, g, b), v = mx / 255, sat = mx ? (mx - mn) / mx : 0;
      if (sat >= 0.25 && v >= 0.2 && mx - mn >= 40) conColor++;
      if (sat < 0.25 || v < 0.2 || mx === mn) continue;
      let h = mx === r ? ((g - b) / (mx - mn)) % 6 : mx === g ? (b - r) / (mx - mn) + 2 : (r - g) / (mx - mn) + 4;
      h = (h * 60 + 360) % 360;
      sumar(nor, h, sat * v * v);
      if (sat >= 0.45) sumar(fue, h, sat * sat * sat * v);
    }
    const total = d.length / 4;
    if (conColor < total * 0.05) {
      portadaGris = true;
      return 40;
    }
    // «Fuertes»: solo si hay bastantes puntos intensos (un 2 % de la portada); si no, el tono normal (luego se oscurece igual).
    const o = fuerte && fue.t >= total * 0.02 ? fue : nor;
    let mejor = 0;
    for (let k = 1; k < 24; k++) if (o.w[k] > o.w[mejor]) mejor = k;
    return o.w[mejor] ? Math.round(((Math.atan2(o.sy[mejor], o.sx[mejor]) * 180) / Math.PI + 360) % 360) : 40;
  }
  // Del tono salen el disco, los campos y un segundo color que contraste
  // (los azules se aclaran para que se lean sobre negro).
  const aclarar = (h) => 12 * Math.max(0, 1 - Math.abs(h - 245) / 55);
  // `sinDisco`: en los pasos intermedios de la transición de color solo cambia la interfaz; el disco se repinta al
  // final (repintarlo en cada paso bloqueaba la ventana medio segundo).
  function ponerAcento(h, sinDisco) {
    const st = document.body.style, h2 = (h + 165) % 360;
    // «Fuertes y oscuros» (solo con la portada): saturados y más bajos de luz, sin llegar a no leerse sobre negro.
    const f = fuerte && modoColor === "portada";
    if (portadaGris && modoColor === "portada") {
      // portada en blanco y negro: grises algo cálidos (más oscuros con «fuertes y oscuros»), sin segundo tono de color
      st.setProperty("--a", `hsl(${h} 8% ${f ? 50 : 62}%)`);
      st.setProperty("--field", `hsl(${h} 12% ${f ? 70 : 80}%)`);
      st.setProperty("--b", `hsl(${h} 6% ${f ? 40 : 48}%)`);
    } else {
      st.setProperty("--a", `hsl(${h} ${f ? 100 : 92}% ${(f ? 45 : 56) + aclarar(h)}%)`);
      st.setProperty("--field", `hsl(${h} ${f ? 100 : 96}% ${(f ? 57 : 70) + aclarar(h) / 2}%)`);
      st.setProperty("--b", `hsl(${h2} ${f ? 100 : 85}% ${(f ? 46 : 60) + aclarar(h2)}%)`);
    }
    tonoVisto = h;
    leerPaleta();
    if (!sinDisco) pintarDisco();
  }
  function quitarAcento() {
    for (const v of ["--a", "--b", "--field"]) document.body.style.removeProperty(v);
    tonoVisto = null;
    leerPaleta();
    pintarDisco();
  }
  function aplicarColor(animado) {
    clearInterval(temporizadorTono);
    for (const [id, m] of [["col-portada", "portada"], ["col-libre", "libre"], ["col-tema", "tema"]]) $(id).setAttribute("aria-pressed", String(modoColor === m));
    $("btn-tema").hidden = modoColor !== "tema";
    $("col-fuerte-l").hidden = modoColor !== "portada";
    $("col-fuerte").checked = fuerte;
    $("tono").hidden = modoColor !== "libre";
    $("tono").value = tonoLibre;
    const destino = modoColor === "libre" ? tonoLibre : modoColor === "portada" ? tonoPortada() : null;
    if (destino == null) return quitarAcento();
    if (!animado || still || tonoVisto === null) return ponerAcento(destino);
    const desde = tonoVisto, dif = ((destino - desde + 540) % 360) - 180;
    let k = 0;
    temporizadorTono = setInterval(() => {
      k++;
      ponerAcento(Math.round((desde + (dif * k) / 6 + 360) % 360), k < 6);
      if (k >= 6) clearInterval(temporizadorTono);
    }, 80);
  }
  function elegirModoColor(m) {
    modoColor = m;
    prefs.color = m;
    guardarPrefs();
    aplicarColor(true);
  }
  function siguienteTema() {
    if (modoColor === "tema") tema = TEMAS[(TEMAS.indexOf(tema) + 1) % TEMAS.length];
    prefs.tema = tema;
    document.body.dataset.theme = tema;
    $("nombre-tema").textContent = NOMBRE_TEMA[tema];
    elegirModoColor("tema");
    avisar(`Paleta ${NOMBRE_TEMA[tema]}`);
  }
  $("col-portada").addEventListener("click", () => elegirModoColor("portada"));
  $("col-libre").addEventListener("click", () => elegirModoColor("libre"));
  $("col-tema").addEventListener("click", () => elegirModoColor("tema"));
  $("btn-tema").addEventListener("click", siguienteTema);
  $("barra-blanca").checked = barraBlanca;
  $("barra-blanca").addEventListener("change", (e) => {
    barraBlanca = e.target.checked;
    quietosPintados = false;
    prefs.barraBlanca = barraBlanca;
    guardarPrefs();
  });
  $("col-fuerte").addEventListener("change", (e) => {
    fuerte = e.target.checked;
    prefs.fuerte = fuerte;
    guardarPrefs();
    tonoVisto = null;
    aplicarColor(false);
  });
  $("tono").addEventListener("input", (e) => {
    tonoLibre = Number(e.target.value);
    prefs.tono = tonoLibre;
    guardarPrefs();
    if (modoColor === "libre") {
      clearInterval(temporizadorTono);
      ponerAcento(tonoLibre);
    }
  });
  // tamaño del disco (Opciones): escala toda la caja del disco y el kaiju, en % (60–140)
  function tamanoDisco(pct, guardar) {
    const n = Math.max(60, Math.min(140, Math.round(Number(pct) / 5) * 5 || 100));
    $("artbox").style.setProperty("--disco", (n / 100).toFixed(2));
    $("disco-tam").value = n;
    $("disco-tam-v").textContent = n + " %";
    if (guardar) {
      prefs.disco = n;
      guardarPrefs();
    }
  }
  $("disco-tam").addEventListener("input", (e) => tamanoDisco(e.target.value, true));
  function tamanoTexto(d) {
    const actual = parseFloat(getComputedStyle(win).fontSize), n = Math.max(12, Math.min(24, actual + d * 2));
    win.style.setProperty("--fs", n + "px");
    prefs.fs = n;
    guardarPrefs();
    fitArt();
    medirIndicadores();
    avisar(`Texto ${n} px`);
  }
  $("btn-texto-menos").addEventListener("click", () => tamanoTexto(-1));
  $("btn-texto-mas").addEventListener("click", () => tamanoTexto(1));

  // ================================================================ teclado

  const TECLAS = { F2: "btn-salida", F3: "btn-vista", F4: "btn-anterior", F5: "btn-play", F6: "btn-siguiente", F7: "btn-peq", F10: "btn-opciones" };
  function pulsar(b) {
    if (!b || b.disabled) return;
    if (b.classList.contains("key")) {
      b.classList.add("down");
      setTimeout(() => b.classList.remove("down"), 130);
    }
    b.click();
  }
  // Saltos con las flechas: se acumulan mientras la búsqueda anterior no ha
  // terminado, para que mantener la tecla no encole decenas de búsquedas.
  let saltoDestino = null, saltando = false;
  async function saltar(delta) {
    if (estadoRepro === "detenido" || !durActual) return;
    saltoDestino = Math.max(0, Math.min(durActual - 0.5, (saltoDestino ?? posActual()) + delta));
    posBase = saltoDestino;
    posT = performance.now();
    if (window.pintarReloj) window.pintarReloj(saltoDestino, durActual);
    if (saltando) return;
    saltando = true;
    try {
      while (saltoDestino != null) {
        const t = saltoDestino;
        await invoke("buscar", { segundos: t });
        if (saltoDestino === t) saltoDestino = null;
      }
    } catch (err) {
      saltoDestino = null;
    } finally {
      saltando = false;
    }
  }

  document.addEventListener("keydown", (e) => {
    if (document.querySelector("dialog[open]")) return;
    const enCampo = /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName) && e.target.type !== "checkbox" && e.target.type !== "radio" && e.target.type !== "range";
    const k = e.key;
    if (k === "F9") {
      e.preventDefault();
      siguienteTema();
      return;
    }
    if (TECLAS[k]) {
      e.preventDefault();
      // F3 desde el PEQ: a la biblioteca.
      if (k === "F3" && vistaActual === "peq") return vista("lib");
      pulsar($(TECLAS[k]));
      return;
    }
    if (k === "Escape") {
      if (popAbierto()) {
        cerrarPops();
        return;
      }
      if (vistaActual === "peq") {
        // Escape dentro de un menú del PEQ solo cierra ese menú (lo hace él).
        if (e.target.closest && e.target.closest("#peq-autoeq-panel, #peq-presets, #peq-exportar-menu")) return;
        const menus = ["peq-presets", "peq-autoeq-panel"].filter((id) => !$(id).hidden);
        if (menus.length) menus.forEach((id) => ($(id).hidden = true));
        // Con la gráfica ampliada, Escape primero la devuelve a su sitio.
        else if (window.peqMaxi && window.peqMaxi(false)) return;
        else if (window.peqCerrar) window.peqCerrar();
        return;
      }
      // Con algo escrito en la búsqueda, Esc primero la vacía (esté o no el cursor en la barra).
      const fb = $("buscar");
      if (fb.value && (vistaActual === "lib" || e.target === fb)) {
        e.preventDefault();
        fb.value = "";
        fb.dispatchEvent(new Event("input", { bubbles: true }));
        fb.blur();
        return;
      }
      if (vistaActual === "lib" && !enCampo && filtroLib) window.ponerFiltroLib(null);
      else if (vistaActual === "lib" && !enCampo) vista("ahora");
      // Dentro de un álbum, Esc vuelve a la lista de álbumes.
      else if (vistaActual === "ahora" && !enCampo) volverAlbumes();
      return;
    }
    if (enCampo || e.ctrlKey || e.metaKey || e.altKey) return;
    // Dentro del álbum, ←/→ avanzan o retroceden 5 s (con Mayús, 30 s).
    if ((k === "ArrowLeft" || k === "ArrowRight") && vistaActual === "ahora" && e.target.type !== "range") {
      e.preventDefault();
      saltar((k === "ArrowRight" ? 1 : -1) * (e.shiftKey ? 30 : 5));
      return;
    }
    // En la biblioteca, Retroceso borra la última letra de la búsqueda aunque la barra no tenga el cursor
    // (y el eco del centro de la pantalla lo muestra igual que al escribir).
    if (k === "Backspace" && vistaActual === "lib" && $("buscar").value) {
      e.preventDefault();
      const f = $("buscar"), fin = f.value.length;
      f.focus();
      f.setRangeText("", fin - 1, fin, "end");
      f.dispatchEvent(new Event("input", { bubbles: true }));
      return;
    }
    if (k === "+") tamanoTexto(1);
    else if (k === "-") tamanoTexto(-1);
    // En la biblioteca (álbumes o pistas), cualquier carácter sin atajo se escribe directamente en el
    // filtro, sin tener que pulsarlo antes. Espacio (reproducir) y C (A/B) ya los ha cogido app.js.
    else if (vistaActual === "lib" && k.length === 1 && k !== " " && !e.defaultPrevented) {
      e.preventDefault();
      const f = $("buscar"), fin = f.value.length;
      f.focus();
      f.setRangeText(k, fin, fin, "end");
      f.dispatchEvent(new Event("input", { bubbles: true }));
    }
  });

  // ================================================================ eco de la búsqueda
  // Al escribir en el filtro de la biblioteca, lo escrito sale en grande en el centro de la pantalla, en ceniza:
  // la última letra entra con un pequeño salto y, tras un segundo sin teclear, el texto se disuelve.
  const eco = $("eco-busqueda"), ecoTx = eco.querySelector(".eco-tx"), ecoNueva = eco.querySelector(".eco-nueva");
  let ecoT = 0, ecoFinT = 0, ecoAntes = "";
  function disolverEco() {
    clearTimeout(ecoT);
    if (eco.hidden) return;
    eco.classList.add("disuelve");
    clearTimeout(ecoFinT);
    ecoFinT = setTimeout(() => { eco.hidden = true; eco.classList.remove("disuelve"); ecoAntes = ""; }, 700);
  }
  $("buscar").addEventListener("input", () => {
    const v = $("buscar").value;
    if (vistaActual !== "lib" || !v.trim()) return disolverEco();
    clearTimeout(ecoFinT);
    eco.classList.remove("disuelve");
    eco.hidden = false;
    // si se añadió una letra al final, esa entra animada; si se borró o se cambió en medio, sin animar
    const anade = v.length > ecoAntes.length && v.startsWith(ecoAntes);
    ecoTx.textContent = anade ? v.slice(0, -1) : v;
    ecoNueva.textContent = anade ? v.slice(-1) : "";
    if (anade) { ecoNueva.classList.remove("entra"); void ecoNueva.offsetWidth; ecoNueva.classList.add("entra"); }
    eco.classList.toggle("largo", v.length > 16);
    ecoAntes = v;
    clearTimeout(ecoT);
    ecoT = setTimeout(disolverEco, 1000);
  });
  $("buscar").addEventListener("blur", () => { clearTimeout(ecoT); ecoT = setTimeout(disolverEco, 400); });

  // ================================================================ reposo
  // Si suena algo, estás en la vista del álbum y no tocas nada en 15 s, la interfaz se apaga
  // y queda solo el disco girando en el centro (con título y artista debajo). Si la ventana está
  // en primer plano, además pasa a pantalla completa (y al despertar vuelve como estaba).
  // Cualquier movimiento, clic o tecla lo despierta; ese primer clic o tecla no hace nada más.
  const REPOSO_MS = 15000;
  let reposoPusoCompleta = false;
  let ultimoToque = performance.now(), reposo = 0, reposoT = 0, reposoXY = null; // reposo: 0 no, 1 apagando, 2 dentro
  const enReposo = () => reposo > 0;
  function rectArte() {
    const r = $("artbox").getBoundingClientRect();
    return { x: r.left, y: r.top, h: r.height };
  }
  // anima la caja del disco desde donde estaba (a) hasta donde queda ahora (FLIP)
  function viajeDisco(a, ms) {
    const ab = $("artbox"), b = rectArte();
    if (!b.h || !a.h) return;
    ab.getAnimations().forEach((x) => x.cancel());
    ab.animate([{ transformOrigin: "0 0", transform: `translate(${a.x - b.x}px, ${a.y - b.y}px) scale(${a.h / b.h})` }, { transformOrigin: "0 0", transform: "none" }],
      { duration: ms, easing: "cubic-bezier(.45,0,.2,1)" });
  }
  // la pantalla se abre desde su sitio hasta llenar la ventana
  function abrirPantalla(r0, ms, alReves) {
    const w = win.getBoundingClientRect();
    const ins = `inset(${r0.top - w.top}px ${w.right - r0.right}px ${w.bottom - r0.bottom}px ${r0.left - w.left}px)`;
    const k = [{ clipPath: ins }, { clipPath: "inset(0px 0px 0px 0px)" }];
    return sleeve.animate(alReves ? k.reverse() : k, { duration: ms, easing: "cubic-bezier(.5,0,.2,1)" });
  }
  function infoReposo() {
    $("ri-t").textContent = $("titulo").textContent;
    $("ri-a").textContent = $("artista").textContent;
  }
  function entrarReposo() {
    if (reposo) return;
    reposo = 1;
    cerrarPops();
    if (document.hasFocus())
      invoke("pantalla_completa", { si: true }).then((hecho) => {
        if (!hecho) return;
        if (reposo) reposoPusoCompleta = true;
        else invoke("pantalla_completa", { si: false }).catch(() => {});   // ya despertó mientras tanto
      }).catch(() => {});
    win.classList.remove("reposo-vuelve");
    win.classList.add("reposo-va");
    reposoT = setTimeout(() => {
      reposo = 2;
      infoReposo();
      const a = rectArte(), r0 = sleeve.getBoundingClientRect();
      win.classList.add("reposo");
      abrirPantalla(r0, 700);
      viajeDisco(a, 1300);
    }, 650);
  }
  function salirReposo() {
    if (!reposo) return;
    clearTimeout(reposoT);
    if (reposoPusoCompleta) {
      reposoPusoCompleta = false;
      invoke("pantalla_completa", { si: false }).catch(() => {});
    }
    ultimoToque = performance.now();
    reposoXY = null;
    if (reposo === 2) {
      const a = rectArte();
      win.classList.remove("reposo");
      viajeDisco(a, 450);
      requestAnimationFrame(fitArt);
    }
    reposo = 0;
    win.classList.remove("reposo-va");
    win.classList.add("reposo-vuelve");
    setTimeout(() => { if (!reposo) win.classList.remove("reposo-vuelve"); }, 500);
  }
  const tocar = () => { ultimoToque = performance.now(); };
  // dentro del reposo el primer clic o tecla solo despierta (no llega a la interfaz)
  const despertar = (e) => {
    if (!enReposo()) return tocar();
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.type === "pointerdown") {
      tragarClic = true;
      setTimeout(() => { tragarClic = false; }, 800);
    }
    salirReposo();
  };
  let tragarClic = false;
  window.addEventListener("click", (e) => {
    if (!tragarClic) return;
    tragarClic = false;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);
  window.addEventListener("keydown", despertar, true);
  window.addEventListener("pointerdown", despertar, true);
  window.addEventListener("wheel", (e) => { if (enReposo()) salirReposo(); else tocar(); }, { capture: true, passive: true });
  window.addEventListener("pointermove", (e) => {
    if (!enReposo()) return tocar();
    // un temblor de un par de píxeles no cuenta
    if (!reposoXY) reposoXY = [e.clientX, e.clientY];
    else if (Math.abs(e.clientX - reposoXY[0]) + Math.abs(e.clientY - reposoXY[1]) > 6) salirReposo();
  }, true);
  // Solo con la ventana en primer plano: dejándola sonando detrás de otras (o en la bandeja) no entra, y si pierde
  // el foco más de un segundo, sale. Al volver a ella cuentan otra vez los 15 s.
  let sinFoco = 0;
  window.addEventListener("focus", tocar);
  setInterval(() => {
    const foco = document.hasFocus() && window.ventanaVisible();
    sinFoco = foco ? 0 : sinFoco + 1;
    const puede = vistaActual === "ahora" && estadoRepro !== "detenido" && !document.querySelector("dialog[open]") && sinFoco < 2;
    if (enReposo()) {
      if (!puede) salirReposo();
      else infoReposo();
    } else if (puede && foco && estadoRepro === "reproduciendo" && performance.now() - ultimoToque > REPOSO_MS) entrarReposo();
  }, 1000);

  // ================================================================ arranque

  document.body.dataset.theme = tema;
  $("nombre-tema").textContent = NOMBRE_TEMA[tema];
  if (prefs.fs >= 12 && prefs.fs <= 24) win.style.setProperty("--fs", prefs.fs + "px");
  tamanoDisco(prefs.disco || 100, false);
  leerPaleta();
  pintarEncima();       // el relieve del centro no depende del color: una vez
  aplicarColor(false);  // (pinta el disco con el color que toque)
  fitArt();
  medirCielo();
  medirIndicadores();
  const roIndicadores = new ResizeObserver(medirIndicadores);
  roIndicadores.observe($("cvSpine"));
  roIndicadores.observe($("cvFire"));
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(medirIndicadores);
  modo("albumes", true);
  pintarAhora();
  requestAnimationFrame(cuadro);
})();
