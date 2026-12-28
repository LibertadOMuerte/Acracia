// Ventana secreta del logo «Acracia» (un huevo de pascua): «acrstat», la pantalla de arranque de una BIOS de los 90 que
// dice cuánto ha sonado música en Acracia, desde cuándo se usa y un número de serie (estadisticas.rs). Es una pantalla
// de 80×22 caracteres en letra de mapa de bits (Unscii, acrstat.css) que se pinta carácter a carácter: el tiempo
// escuchado contando como la prueba de memoria (y en cifras grandes de bloques), la tabla de configuración con marco
// doble y abajo «Pulse ESC para salir» y la cadena de identificación de la BIOS. Al abrirse, la cuenta sube de cero
// hasta el total y luego aparece la tabla. El tiempo avanza segundo a segundo mientras suena música.
"use strict";

(() => {
  // La pantalla, en caracteres.
  const COLUMNAS = 80, FILAS = 22;
  const X = 2;                                          // margen izquierdo, como el texto de la BIOS
  const FILA_PRUEBA = 1, FILA_CIFRAS = 3, FILA_TABLA = 10;
  const FILA_SALIR = FILAS - 2, FILA_ID = FILAS - 1;
  const ANCHO_CUENTA = 9;                               // «  1124827»: la cifra de la prueba no se mueve al contar
  const TABLA = { x: 2, ancho: 76, division: 39 };      // la tabla de configuración y su raya del medio
  const ANCHO_ROTULO = 13;                              // «En uso desde » · «N.º de serie »

  // Las cifras grandes: cada celda del glifo son dos caracteres de ancho (un cuadrado) y una fila de alto.
  const ANCHO_PUNTO = 2, HUECO_CIFRA = 2;
  const CIFRAS_HORAS = 4;          // «0312»: como un contador
  const GLIFOS = {
    0: ["###", "#.#", "#.#", "#.#", "###"], 1: [".#.", "##.", ".#.", ".#.", "###"],
    2: ["###", "..#", "###", "#..", "###"], 3: ["###", "..#", "###", "..#", "###"],
    4: ["#.#", "#.#", "###", "..#", "..#"], 5: ["###", "#..", "###", "..#", "###"],
    6: ["###", "#..", "###", "#.#", "###"], 7: ["###", "..#", "..#", "..#", "..#"],
    8: ["###", "#.#", "###", "#.#", "###"], 9: ["###", "#.#", "###", "..#", "###"],
    ":": [".", "#", ".", "#", "."],
  };
  const UNIDADES = ["horas", "minutos", "segundos"];

  // Caracteres. Lo encendido de las cifras son espacios con el fondo en el acento y no «█»: el bloque de la letra deja
  // rayas finas entre filas cuando el navegador redondea la línea base.
  const MARCO = { ai: "╔", ad: "╗", bi: "╚", bd: "╝", h: "═", v: "║", si: "╟", sd: "╢", s: "─", sa: "┬", ba: "╧", d: "│" };
  const LLENO = " ";

  // Tiempos.
  const CUENTA_MS = 300;           // lo que tarda la cuenta en subir hasta el total
  const TIC_MS = 1000;             // el tiempo escuchado se repinta cada segundo
  const ALTO_CELDA_PX = 16;        // la letra es de 8×16 píxeles: se escala a píxeles enteros de la pantalla

  const MINUTOS_POR_HORA = 60;
  const SEGUNDOS_POR_HORA = MINUTOS_POR_HORA * SEGUNDOS_POR_MINUTO; // las unidades vienen de app.js
  const DIGITOS_ANYO = 2;          // «14/11/26» en la cadena de la BIOS, como entonces

  // Textos.
  const TEXTO_PRUEBA = "Tiempo escuchado :", TEXTO_OK = "OK", TEXTO_FALLO = "FALLO";
  const TITULO_TABLA = "Configuración del oyente";
  const TEXTO_DESDE = "En uso desde", TEXTO_DIAS = "Días en uso", TEXTO_SERIE = "N.º de serie", TEXTO_LICENCIA = "Licencia";
  const LICENCIA = "Registrada";
  const SALIR = ["Pulse ", "ESC", " para salir"];
  const ID_NOMBRE = "ACRACIA", ID_FIN = "00";
  const NO_LEIDO = "?";

  const dialogo = $("dialogo-acrstat"), pantalla = $("as-pantalla");
  let datos = null, version = "", segundos = 0, mostrados = 0, ultimoTic = 0, listo = false, tic = 0, cuenta = 0;

  const dos = (n) => String(n).padStart(2, "0");

  function partesTiempo(s) {
    const total = Math.max(0, Math.floor(s));
    return [
      String(Math.floor(total / SEGUNDOS_POR_HORA)).padStart(CIFRAS_HORAS, "0"),
      dos(Math.floor((total % SEGUNDOS_POR_HORA) / SEGUNDOS_POR_MINUTO)),
      dos(total % SEGUNDOS_POR_MINUTO),
    ];
  }

  // La fecha del primer uso y los días desde entonces (null si no se pudo leer).
  function primerUso() {
    if (!datos || !datos.primer_uso) return null;
    const f = new Date(datos.primer_uso * MS_POR_SEGUNDO);
    return { f, dias: Math.max(0, Math.floor((Date.now() - f.getTime()) / MS_POR_DIA)) };
  }
  const fecha = (f, anyo = String(f.getFullYear())) => `${dos(f.getDate())}/${dos(f.getMonth() + 1)}/${anyo}`;

  // ---- La pantalla: una rejilla de caracteres, cada uno con su color (una clase) ----

  const nueva = () => Array.from({ length: FILAS }, () => Array.from({ length: COLUMNAS }, () => [" ", ""]));

  // Escribe tramos [texto, clase] seguidos desde x y devuelve dónde acaba.
  function escribir(p, x, y, ...tramos) {
    for (const [texto, clase = ""] of tramos) {
      for (const c of texto) {
        if (x >= 0 && x < COLUMNAS) p[y][x] = [c, clase];
        x++;
      }
    }
    return x;
  }

  // «Tiempo escuchado :   1124827 s OK», como la prueba de memoria.
  function prueba(p) {
    const cifra = datos ? String(Math.floor(mostrados)).padStart(ANCHO_CUENTA) : NO_LEIDO.padStart(ANCHO_CUENTA);
    const fin = !listo ? "" : datos ? ` ${TEXTO_OK}` : ` ${TEXTO_FALLO}`;
    escribir(p, X, FILA_PRUEBA, [TEXTO_PRUEBA, "tenue"], [` ${cifra} s`, "valor"], [fin, datos ? "valor" : "fallo"]);
  }

  const anchoGlifo = (c) => GLIFOS[c][0].length * ANCHO_PUNTO;

  // Pinta un glifo grande y devuelve dónde acaba.
  function glifo(p, x, y, c) {
    GLIFOS[c].forEach((fila, f) => {
      [...fila].forEach((punto, k) => {
        if (punto === "#") escribir(p, x + k * ANCHO_PUNTO, y + f, [LLENO.repeat(ANCHO_PUNTO), "lleno"]);
      });
    });
    return x + anchoGlifo(c);
  }

  // «0312:27:05» en grande, centrado, con la unidad centrada bajo cada grupo.
  function cifras(p, y, partes) {
    const anchoGrupo = (t) => [...t].reduce((a, c) => a + anchoGlifo(c), 0) + (t.length - 1) * HUECO_CIFRA;
    const anchoDosPuntos = HUECO_CIFRA + anchoGlifo(":") + HUECO_CIFRA;
    const total = partes.reduce((a, t) => a + anchoGrupo(t), 0) + (partes.length - 1) * anchoDosPuntos;
    const alto = GLIFOS[0].length;
    let x = Math.floor((COLUMNAS - total) / 2);
    partes.forEach((t, i) => {
      if (i) x = glifo(p, x + HUECO_CIFRA, y, ":") + HUECO_CIFRA;
      const inicio = x;
      [...t].forEach((c, k) => { x = glifo(p, x + (k ? HUECO_CIFRA : 0), y, c); });
      const ud = UNIDADES[i];
      escribir(p, inicio + Math.floor((x - inicio - ud.length) / 2), y + alto, [ud, "tenue"]);
    });
  }

  // «En uso desde : 14/11/2026»
  function dato(p, x, y, rotulo, valor) {
    escribir(p, x, y, [rotulo.padEnd(ANCHO_ROTULO), "tenue"], [": ", "tenue"], [valor, "valor"]);
  }

  // La tabla de configuración del final del arranque: marco doble, título, raya y dos columnas «rótulo : valor».
  function tabla(p, y) {
    const { x, ancho, division } = TABLA, dentro = ancho - 2, d = x + ancho - 1, medio = x + division;
    const h = (n, c = MARCO.h) => c.repeat(n);
    escribir(p, x, y, [MARCO.ai + h(dentro) + MARCO.ad, "marco"]);
    escribir(p, x, y + 1, [MARCO.v, "marco"]);
    escribir(p, x + 1 + Math.floor((dentro - TITULO_TABLA.length) / 2), y + 1, [TITULO_TABLA, "rotulo"]);
    escribir(p, d, y + 1, [MARCO.v, "marco"]);
    escribir(p, x, y + 2, [MARCO.si + h(division - 1, MARCO.s) + MARCO.sa + h(ancho - division - 2, MARCO.s) + MARCO.sd, "marco"]);
    const uso = primerUso();
    const filas = [
      [TEXTO_DESDE, uso ? fecha(uso.f) : NO_LEIDO, TEXTO_SERIE, (datos && datos.serie) || NO_LEIDO],
      [TEXTO_DIAS, uso ? String(uso.dias) : NO_LEIDO, TEXTO_LICENCIA, datos ? LICENCIA : NO_LEIDO],
    ];
    filas.forEach(([r1, v1, r2, v2], i) => {
      const f = y + 3 + i;
      escribir(p, x, f, [MARCO.v, "marco"]);
      dato(p, x + 2, f, r1, v1);
      escribir(p, medio, f, [MARCO.d, "marco"]);
      dato(p, medio + 2, f, r2, v2);
      escribir(p, d, f, [MARCO.v, "marco"]);
    });
    escribir(p, x, y + 3 + filas.length, [MARCO.bi + h(division - 1) + MARCO.ba + h(ancho - division - 2) + MARCO.bd, "marco"]);
  }

  // «14/11/26-ACRACIA-0.2.0-ACRK7Q9XR4M2HPA-00»: la cadena de identificación de abajo a la izquierda.
  function cadenaId() {
    const uso = primerUso();
    const partes = [
      uso ? fecha(uso.f, String(uso.f.getFullYear()).slice(-DIGITOS_ANYO)) : NO_LEIDO,
      ID_NOMBRE,
      version,
      ((datos && datos.serie) || "").replaceAll("-", ""),
      ID_FIN,
    ];
    return partes.filter(Boolean).join("-");
  }

  function componer() {
    const p = nueva();
    prueba(p);
    if (datos) cifras(p, FILA_CIFRAS, partesTiempo(mostrados)); // sin registro no se inventa un cero
    if (listo) {
      tabla(p, FILA_TABLA);
      escribir(p, X, FILA_ID, [cadenaId(), "tenue"]);
    }
    escribir(p, X, FILA_SALIR, [SALIR[0], "tenue"], [SALIR[1], "marca"], [SALIR[2], "tenue"]);
    return p;
  }

  // La rejilla a HTML: un <span> por tramo del mismo color.
  function volcar(p) {
    return p.map((fila) => {
      let html = "", clase = "", tramo = "";
      const cerrar = () => {
        if (tramo) html += clase ? `<span class="${clase}">${esc(tramo)}</span>` : esc(tramo);
        tramo = "";
      };
      for (const [c, k] of fila) {
        if (k !== clase) {
          cerrar();
          clase = k;
        }
        tramo += c;
      }
      cerrar();
      return html;
    }).join("\n");
  }

  function pintar() {
    pantalla.innerHTML = volcar(componer());
    const [h, m, s] = partesTiempo(mostrados);
    const uso = primerUso();
    pantalla.setAttribute("aria-label", !listo ? TEXTO_PRUEBA : !datos ? `${TEXTO_PRUEBA} ${TEXTO_FALLO}`
      : `Tiempo escuchado: ${h} horas, ${m} minutos y ${s} segundos. En uso desde ${uso ? fecha(uso.f) : NO_LEIDO}. Número de serie ${datos.serie || NO_LEIDO}.`);
  }

  // La letra es de píxeles: con escalas de pantalla fraccionarias (125 %, 150 %) se emborronaría, así que va al
  // múltiplo entero de píxeles reales más cercano.
  function escalar() {
    const dpr = window.devicePixelRatio || 1;
    pantalla.style.fontSize = `${(ALTO_CELDA_PX * Math.max(1, Math.round(dpr))) / dpr}px`;
  }

  // La cuenta sube de cero hasta el total, como la prueba de memoria, y luego dice OK y aparece la tabla (al momento si
  // se pide menos movimiento). La pantalla tiene siempre el mismo tamaño: no se mueve nada.
  function contarHastaElTotal() {
    const terminar = () => {
      mostrados = segundos;
      listo = true;
      cuenta = 0;
      pintar();
    };
    mostrados = 0;
    listo = false;
    pintar();
    if (!datos || (window.sinMovimiento && window.sinMovimiento())) return terminar();
    const t0 = performance.now();
    const paso = (ahora) => {
      const avance = Math.max(0, (ahora - t0) / CUENTA_MS); // el primer cuadro puede ser de antes de t0
      if (avance >= 1) return terminar();
      mostrados = segundos * avance;
      pintar();
      cuenta = requestAnimationFrame(paso);
    };
    cuenta = requestAnimationFrame(paso);
  }

  function contar() {
    const ahora = performance.now();
    const suena = typeof estado !== "undefined" && estado && estado.reproduccion === "reproduciendo";
    if (suena) segundos += (ahora - ultimoTic) / MS_POR_SEGUNDO;
    ultimoTic = ahora;
    if (suena && listo) {
      mostrados = segundos;
      pintar();
    }
  }

  async function abrir() {
    if (dialogo.open) return;
    datos = null;
    try {
      datos = await invoke("estadisticas_escucha");
    } catch (err) {
      console.error("acrstat:", err);
    }
    segundos = datos ? datos.segundos : 0;
    await document.fonts.load(`${ALTO_CELDA_PX}px Unscii`).catch(() => {});
    escalar();
    dialogo.showModal();
    contarHastaElTotal();
    ultimoTic = performance.now();
    tic = setInterval(contar, TIC_MS);
  }

  try {
    window.__TAURI__.app.getVersion().then((v) => { version = v; }).catch(() => {});
  } catch {}
  dialogo.addEventListener("close", () => {
    clearInterval(tic);
    cancelAnimationFrame(cuenta);
  });
  // Un clic fuera de la ventana (en el fondo oscuro) también la cierra.
  dialogo.addEventListener("click", (ev) => {
    const r = dialogo.getBoundingClientRect();
    if (ev.clientX < r.left || ev.clientX > r.right || ev.clientY < r.top || ev.clientY > r.bottom) dialogo.close();
  });
  $("btn-banda").addEventListener("click", (ev) => {
    ev.stopPropagation();
    abrir();
  });
})();
