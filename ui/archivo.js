// El archivo de una canción: verlo en su carpeta y su información (lo que es, su volumen medido y sus etiquetas).
// Rust: comandos/archivo.rs. Se abre con el clic derecho.
"use strict";

(() => {
  const CANALES = Object.freeze({ 1: "Mono", 2: "Estéreo" });
  const FRECUENCIA_MHZ_DESDE = 1e6;     // el DSD se dice en MHz
  const UNIDADES = Object.freeze(["bytes", "kB", "MB", "GB"]);
  const BYTES_POR_UNIDAD = 1024;
  const COPIADA_MS = 1500;
  const SIN_DATO = "—";

  const dlg = $("dialogo-archivo");
  let turno = 0;          // descarta respuestas de una apertura anterior
  let pista = null, ruta = "";

  const numero = (n, decimales = 1) => n.toLocaleString("es", { minimumFractionDigits: decimales, maximumFractionDigits: decimales }).replace("-", "−");
  const conSigno = (n) => (n > 0 ? "+" : "") + numero(n);
  const fecha = (s) => (s == null ? SIN_DATO : new Date(s * MS_POR_SEGUNDO).toLocaleDateString("es", { day: "numeric", month: "short", year: "numeric" }));
  const frecuencia = (hz) => (hz >= FRECUENCIA_MHZ_DESDE ? `${(hz / FRECUENCIA_MHZ_DESDE).toLocaleString("es", { maximumFractionDigits: 1 })} MHz`
    : `${(hz / HZ_POR_KHZ).toLocaleString("es", { maximumFractionDigits: 1 })} kHz`);
  function tamano(bytes) {
    let n = bytes, u = 0;
    while (n >= BYTES_POR_UNIDAD && u < UNIDADES.length - 1) { n /= BYTES_POR_UNIDAD; u++; }
    return `${numero(n, u ? 1 : 0)} ${UNIDADES[u]}`;
  }

  // Cada dato, siempre en el mismo sitio: el que falta deja una raya.
  function pintar(id, datos) {
    $(id).innerHTML = datos.map(([n, v]) => `<div><dt>${esc(n)}</dt><dd>${esc(v ?? SIN_DATO)}</dd></div>`).join("");
  }
  function pintarDatos(p, f) {
    const tasa = f && (f.tasa || (p.bits && p.frecuencia && p.canales ? Math.round(p.bits * p.frecuencia * p.canales / 1000) : null));
    pintar("ar-datos", [
      ["Formato", nombreFormato(p)],
      ["Bits", p.bits ? `${p.bits} ${p.bits === 1 ? "bit" : "bits"}` : null],
      ["Frecuencia", p.frecuencia ? frecuencia(p.frecuencia) : null],
      ["Canales", p.canales ? CANALES[p.canales] || String(p.canales) : null],
      ["Duración", tiempo(p.duracion)],
      ["Tasa", tasa ? `${tasa.toLocaleString("es")} kbps` : null],
      [f && f.disco ? "Tamaño del SACD" : "Tamaño", f ? tamano(f.tamano) : null],
      ["Modificado", f ? fecha(f.modificado) : null],
      ["Creado", f ? fecha(f.creado) : null],
    ]);
  }
  // v: { lufs, pico_db, rango }, o el texto que va en su lugar mientras se mide.
  function pintarVolumen(v, g) {
    const medida = (n, texto) => (typeof v === "string" ? v : n == null ? null : texto(n));
    const ganancia = (n) => (n == null ? null : `${conSigno(n)} dB`);
    pintar("ar-volumen", [
      ["Sonoridad", medida(v.lufs, (n) => `${numero(n)} LUFS`)],
      ["Pico real", medida(v.pico_db, (n) => `${conSigno(n)} dBTP`)],
      ["Rango dinámico", medida(v.rango, (n) => `${numero(n)} LU`)],
      ["ReplayGain canción", ganancia(g && g.pista)],
      ["ReplayGain álbum", ganancia(g && g.album)],
    ]);
  }
  function pintarEtiquetas(etiquetas) {
    $("ar-sin-etiquetas").hidden = etiquetas.length > 0;
    $("ar-etiquetas").innerHTML = etiquetas.map(([n, v]) => `<div><dt>${esc(n)}</dt><dd>${esc(v)}</dd></div>`).join("");
  }
  function mensaje(texto, mal = false) {
    const m = $("ar-msj");
    m.textContent = texto;
    m.classList.toggle("mal", mal);
  }
  function pintarPortada(id) {
    const img = $("ar-portada");
    img.hidden = true;
    const mio = turno;
    invoke("portada", { id }).then((u) => {
      if (!u || mio !== turno) return;
      img.src = u;
      img.hidden = false;
    }).catch(() => {});
  }

  window.abrirArchivo = async (id) => {
    const p = pistas.find((x) => x.id === id);
    if (!p) return;
    const mio = ++turno;
    pista = p;
    ruta = "";
    $("ar-titulo").textContent = p.titulo;
    $("ar-de").textContent = [p.artista, p.album].filter(Boolean).join(" · ");
    $("ar-ruta").textContent = p.ruta;
    $("ar-copiar").disabled = $("ar-carpeta").disabled = true;
    mensaje("");
    pintarPortada(id);
    pintarDatos(p, null);
    pintarVolumen("Midiendo…", null);
    pintarEtiquetas([]);
    $("ar-sin-etiquetas").hidden = true;
    if (!dlg.open) dlg.showModal();
    $("ar-cuerpo").scrollTop = 0;
    $("ar-cerrar").focus();
    let f;
    try {
      f = await invoke("archivo_ficha", { id });
    } catch (e) {
      if (mio === turno) { mensaje(String(e), true); pintarVolumen({}, null); }
      return;
    }
    if (mio !== turno) return;
    ruta = f.ruta;
    $("ar-ruta").textContent = ruta;
    $("ar-copiar").disabled = $("ar-carpeta").disabled = false;
    pintarDatos(p, f);
    pintarVolumen("Midiendo…", f.replaygain);
    pintarEtiquetas(f.etiquetas);
    const v = await invoke("archivo_medir", { id }).catch((e) => {
      if (mio === turno) mensaje(`No se pudo medir el volumen: ${e}`, true);
      return {};
    });
    if (mio === turno) pintarVolumen(v, f.replaygain);
  };

  const verEnCarpeta = (ids) => invoke("ver_en_carpeta", { ids });

  // Las opciones del menú del clic derecho. `que`: «canción», «canciones» o «álbum»; la información es de un solo archivo.
  window.opcionesArchivo = (ids, que) => [
    { texto: que === "álbum" ? "Ver el álbum en carpeta" : "Ver en carpeta", accion: () => verEnCarpeta(ids).catch((e) => avisar(String(e))) },
    ...(que === "canción" ? [{ texto: "Ver información del archivo…", accion: () => window.abrirArchivo(ids[0]) }] : []),
  ];

  $("ar-carpeta").addEventListener("click", () => verEnCarpeta([pista.id]).catch((e) => mensaje(String(e), true)));
  $("ar-copiar").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(ruta);
      mensaje("Ruta copiada");
      setTimeout(() => { if ($("ar-msj").textContent === "Ruta copiada") mensaje(""); }, COPIADA_MS);
    } catch (_) {
      // Sin permiso de portapapeles: la ruta queda seleccionada para Ctrl+C.
      getSelection().selectAllChildren($("ar-ruta"));
    }
  });
  $("ar-cerrar").addEventListener("click", () => dlg.close());
  dlg.addEventListener("close", () => { turno++; invoke("archivo_dejar_de_medir").catch(() => {}); });
})();
