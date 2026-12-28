// Menú del ecualizador paramétrico. La interfaz solo edita la configuración
// (bandas, preamp); las curvas que dibuja las calcula el motor con los mismos
// filtros que suenan, a la frecuencia de muestreo en uso.
"use strict";

(() => {
  const ESPECTRO_MS = 40;
  const PREVISUALIZAR_CREACION_MS = 120;
  const PREVISUALIZAR_EDICION_MS = 100;
  const REPETICION_MS = 45;
  const PULSACION_LARGA_MS = 380;
  const ABRIR_AUTOEQ_MS = 50;
  const AGRUPAR_CAMBIOS_MS = 400;
  const GUARDAR_MS = 500;              // se guarda cuando el control lleva este rato quieto
  const ACENTO_MS = 400;               // el acento (--a) se vuelve a leer como mucho cada tanto
  const MEZCLA_AB_MS = 420;            // la gráfica se funde de A a B en este tiempo
  const POTENCIA_FRENADO = 3;          // la mezcla frena al final (curva cúbica)
  const AB_MANDA_PEDIDO_MS = 400;      // tras pedir un lado, lo pedido manda sobre lo que diga el motor
  const AB_MANDA_INTERCAMBIO_MS = 600; // lo mismo al intercambiar A y B
  const HIST_MAX = 60;                 // cambios que se pueden deshacer
  const PREFIJO_PRESET = "preset:";

  const { NOMBRE_TIPO, F_MIN_HZ: F_MIN, F_MAX_HZ: F_MAX, valorEn, valorConHuecos, enRango } = curvasEq;
  const ICONO_TIPO = { PK: "0,6.5 4,6.5 6,1.5 8,1.5 10,6.5 14,6.5", LSQ: "0,1.5 4,1.5 8,6.5 14,6.5", HSQ: "0,6.5 6,6.5 10,1.5 14,1.5" };
  const G_MIN = -24, G_MAX = 12, Q_MIN = 0.1, Q_MAX = 10;
  // Lo que admite el motor al escribir un valor (los deslizadores y la
  // gráfica abarcan menos).
  const F_MIN_NUM = 10, F_MAX_NUM = 24000, G_LIMITE = 30, Q_MAX_NUM = 30;
  // Por encima de este Q un shelf ya no se puede reproducir bien a 44.1 o
  // 48 kHz si está en agudos (resonancias pegadas a Nyquist).
  const Q_MAX_SHELF = 4;
  const DECIMALES_Q = 3;
  const esShelf = (b) => b && b.tipo !== "PK";
  const qMax = (b) => (esShelf(b) ? Q_MAX_SHELF : Q_MAX_NUM);
  // Frecuencia: décimas por debajo de 100 Hz, Hz enteros por encima.
  const F_GRAVES_FINOS_HZ = 100;
  const redondearF = (f) => (f < F_GRAVES_FINOS_HZ ? Math.round(f * DECIMAS) / DECIMAS : Math.round(f));
  const textoF = (f) => (f < F_GRAVES_FINOS_HZ ? String(redondearF(f)) : String(Math.round(f)));
  const EJE_F = [F_MIN, F_MAX];
  const MARGEN = { izq: 32, der: 8, arr: 8, aba: 18 };
  // Bandas
  const MAX_BANDAS = 32;
  const F_NUEVA_BANDA_HZ = 1000;
  const Q_NUEVA_BANDA = 1;
  // Doble clic en un parámetro (su rótulo o su barra): vuelve al valor de una banda nueva
  const PREDETERMINADO = Object.freeze({ tipo: "PK", frecuencia: F_NUEVA_BANDA_HZ, ganancia_db: 0, q: Q_NUEVA_BANDA });
  const IMAN_CERO_DB = 0.3;            // arrastrando la ganancia, tan cerca del 0 se queda en 0 dB
  const AB_MANTENER_MS = 350;          // C mantenida más que esto: comparación momentánea (al soltar, vuelve)
  const PASO_F_HZ = 10;                // botones de frecuencia: 10 Hz por paso…
  const PASO_F_GRAVES_HZ = 1;          // …y 1 Hz por debajo de F_GRAVES_FINOS_HZ
  const CASI_NADA_HZ = 0.001;          // bajando desde justo ahí ya se usa el paso fino
  const PASO_GANANCIA_DB = 0.1;
  // Los filtros de una curva objetivo tienen límites propios de ganancia y Q.
  const CAMPOS_OBJETIVO = Object.freeze({
    frecuencia: { min: F_MIN_NUM, max: F_MAX_NUM, paso: 1, decimales: 0 },
    ganancia_db: { min: -24, max: 24, paso: PASO_GANANCIA_DB, decimales: 1 },
    q: { min: Q_MIN, max: 20, paso: 0.01, decimales: 2 },
  });
  const TITULO_PREAMP = Object.freeze({
    mano: "Arrastra para cambiar la preamplificación (Mayús: fino; también las flechas del teclado). Doble clic: Automático",
    auto: "Preamplificación automática: quita «Automático» para moverla a mano",
  });
  // La cabecera de Bandas sin banda elegida: sin ninguna, cómo añadir una.
  const TEXTO_SIN_BANDA = Object.freeze({ sin_bandas: "Haz doble clic para agregar una banda", ninguna_elegida: "Ninguna banda elegida" });
  // La tecla larga del menú Perfil y la pista de su campo: crear un perfil nuevo o poner nombre a la EQ que suena.
  const TECLA_CREAR = "Crear perfil nuevo";
  const PISTA_NOMBRE = "Nombre del perfil"; // tenue en el campo vacío, hasta la primera letra
  const PASO_REGLA_PREAMP_DB = 3;      // la regla del preamp: una fila de puntos guía cada 3 dB…
  const ROTULO_REGLA_PREAMP_DB = 12;   // …y su cifra cada 12 dB (+12, 0, −12, −24)
  const FACTOR_Q_PASO = 1.1;           // Q: un 10 % por paso (botones y rueda)
  const PASOS_DESLIZADOR_LOG = 1000;   // los deslizadores de frecuencia y Q van de 0 a 1000 (index.html)
  // Pulsación mantenida: cuántos pasos por repetición según los segundos pulsado.
  const REPETICION_RAPIDA = Object.freeze({ desde_s: 2.5, pasos: 10 });
  const REPETICION_MEDIA = Object.freeze({ desde_s: 1.2, pasos: 5 });
  // Gráfica: escala de dB, zoom y tolerancias
  const ZG_LIM = [-36, 24];
  // Escala de dB automática: ±6 si la EQ es suave, ±12 o −24..+12 cuando hace falta.
  const NIVELES = [[-6, 6], [-12, 12], [-24, 12]];
  const HOLGURA_CRECER_DB = 0.5;       // crece en cuanto una curva se acerca a menos de esto del borde…
  const HOLGURA_ENCOGER_DB = 1.5;      // …y encoge solo si sobra al menos esto (para no bailar)
  const DESBORDE_CURVA_DB = 3;         // las curvas se trazan hasta algo fuera de la vista (salen del marco)
  const TOLERANCIA_VISTA_DB = 0.01;
  const EPSILON = 1e-9;
  const EPSILON_MULTIPLO = 1e-6;
  const REFERENCIA_MEDIDA_HZ = 1000;   // la respuesta de los auriculares, a 0 dB en 1 kHz
  const MEZCLA_NULA = 0.001;           // con menos mezcla hacia B, la medida con B ni se calcula
  const UMBRAL_PERFIL_B = 0.5;        // mostrar los datos del perfil dominante durante la transición
  const MEZCLA_VISIBLE = 0.01;         // la recta de «B sin EQ» empieza a dibujarse
  const ZOOM_RUEDA = 1.2;
  const ZOOM_BOTON = 1.5;
  const ZOOM_F_MIN_RANGO = 1.5;        // con zoom se ve al menos de f a 1,5·f
  const ZOOM_G_MIN_DB = 3;             // y al menos 3 dB de alto
  const ARRASTRE_FINO = 0.1;           // con Mayús, el nodo va a una décima de la velocidad
  const KHZ_UN_DECIMAL_HZ = 10000;     // desde 10 kHz, los kHz con un decimal (si no, con dos)
  const SIN_SIGNO_HASTA_DB = 0.049;    // valores tan pequeños se escriben sin + ni −
  // Marcas de frecuencia: 20, 50, 100, 200… y más tupidas con zoom.
  const MARCAS_F = Object.freeze({ anchas: [1, 2, 5], medias: [1, 1.5, 2, 3, 5, 7], finas: [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 7, 8, 9] });
  const MARCAS_ANCHAS_DESDE_RANGO = 100, MARCAS_ANCHAS_HASTA_PX = 1400, MARCAS_MEDIAS_DESDE_RANGO = 12;
  // Rejilla de dB: unas 6 a 14 líneas a la vista, con número en una sí y otra no.
  const PASOS_REJILLA_DB = [0.5, 1, 2, 3, 6];
  const LINEAS_REJILLA_MIN = 6, LINEAS_REJILLA_MAX = 14, PX_POR_LINEA_REJILLA = 24;
  const ROTULO_DB_DX = 5, ROTULO_DB_MARGEN = 4;              // números del eje de dB
  const ROTULO_F_MARGEN_IZQ = 8, ROTULO_F_MARGEN_DER = 10, ROTULO_F_HUECO = 8;   // números del eje de frecuencia
  // Letra de la gráfica: más pequeña en una gráfica estrecha.
  const FUENTE_MONO = `'Roboto Mono', "DejaVu Sans Mono", monospace`;
  const LETRA_GRAFICA_PX = 9, LETRA_GRAFICA_ESTRECHA_PX = 8, GRAFICA_ESTRECHA_PX = 420;
  // Columnas de segmentos de tu EQ, a tercios de octava.
  const COLUMNAS = 31;
  const DB_POR_SEGMENTO = 1.5;
  const SEGMENTO_SE_ENCIENDE = 0.35;   // se enciende el segmento al llegar a un 65 % de él
  const HUECO_SEGMENTO_PX = 2, ANCHO_MIN_SEGMENTO_PX = 2;
  // Grosor, trazo y transparencia de las curvas.
  const GROSOR = Object.freeze({ fino: 1, curva: 1.5, eq: 2 });
  const RAYA = Object.freeze({ sonda: [1, 2], rejilla: [1, 3], medida: [2, 2], objetivo: [5, 3], b: [5, 3], grafica: [3, 3], elegida: [1, 2] });
  const ALFA_EQ_APAGADA = 0.4;         // segmentos con la EQ apagada o escuchando B
  const ALFA_B_MIN = 0.45;             // el perfil B se aviva al pasar a B
  const ATENUAR_A_EN_B = 0.6;
  const ALFA_EQ_DESACTIVADA = 0.35;
  const ALFA_CURVA_EQ = 0.5;           // tu EQ, translúcida para que se lean las de debajo
  const ALFA_NODO_APAGADO = 0.55;
  // Nodos (los cuadritos numerados)
  const NODO_LADO_PX = 15;
  const MARGEN_NODO_DB = 1;            // los nodos no tocan el borde de arriba ni el de abajo
  const RADIO_AGARRE_PX = 15;
  const ESCALA_DISTANCIA_NODO = 1.4;
  // Sonda (inspeccionar, como squig.link): punto en cada curva y cuadro con los valores.
  const SONDA = Object.freeze({
    PUNTO_PX: 5, PUNTO_INTERIOR_PX: 3,
    LETRA_PX: 9, FILA_PX: 13,
    SEPARACION_PX: 6,                  // del borde de la gráfica
    MARGEN_PX: 6, RELLENO_ALTO_PX: 8,
    ANCHO_IZQUIERDA_PX: 14, NOMBRE_X_PX: 16, HUECO_VALOR_PX: 10, HUECO_DELTA_PX: 8, MARGEN_DERECHO_PX: 8,
    MUESTRA_ANCHO_PX: 6, MUESTRA_ALTO_PX: 2,
  });
  // Espectro de lo que suena, de fondo: 240 puntos en dBFS de 20 Hz a 20 kHz (comando «espectro»).
  const ESP_N = 240, ESP_FMIN = F_MIN, ESP_FMAX = F_MAX, ESP_SUELO = -90;
  const ESP_DT_MAX_S = 0.2;            // tras una pausa larga no cae de golpe
  const ESP_CAIDA_DB_S = 24;           // cae despacio…
  const ESP_SUBIDA = 0.6;              // …y sube rápido (parte de la diferencia por lectura)
  const ESP_SIN_SENAL_DB = 10;         // sin señal, baja hacia esto por debajo del suelo y se apaga
  // Datos de la exportación a Poweramp
  const DIFERENCIA_VISIBLE_DB = 0.1;
  // La flecha de las bandas en la barra (el texto sube lo justo para no taparla)
  const RELLENO_BANDA_PX = 16, FLECHA_BANDA_PX = 20;
  const ACENTO_POR_DEFECTO = "#ffa24d";
  // Colores de la gráfica (los mismos de la leyenda en peq.css).
  const C = { fondo: "#000", sonda: "#8d8d96", sondaFondo: "rgba(0,0,0,.88)", espectro: "rgba(104,128,166,.34)", espectroLinea: "rgba(160,182,214,.7)",
    eq: ACENTO_POR_DEFECTO, eqSeg: "rgba(255,162,77,.36)", segOff: "#0e0b05", ink: "#fff0b8", dim: "#a09a8a", tgt: "#7be07b", b: "#a3a3ab", gr: "#d6a3ff", claw: "#ffd23f", off: "#5d5a4e", offTx: "#6a6448", rejilla: "#15140e", cero: "#4a4636", eje: "#5e5a4a" };
  // La curva y las barras de la EQ van en el acento (el color de la portada que suena, o el del tema), como el
  // resto de la consola: se lee de --a como mucho cada 400 ms y se pasa a rgb para el lienzo.
  {
    const conv = document.createElement("canvas").getContext("2d");
    // `fillStyle` devuelve «#rrggbb» (opaco) o «rgba(r, g, b, a)».
    const aRgb = (h) => (h[0] === "#" ? h.match(/[0-9a-f]{2}/gi).map((x) => parseInt(x, 16)) : (h.match(/[\d.]+/g) || []).slice(0, CANALES_RGB).map(Number));
    let ult = -Infinity, rgb = aRgb(ACENTO_POR_DEFECTO);
    const acento = () => {
      const t = performance.now();
      if (t - ult > ACENTO_MS) {
        ult = t;
        conv.fillStyle = ACENTO_POR_DEFECTO;
        conv.fillStyle = getComputedStyle(document.body).getPropertyValue("--a").trim() || ACENTO_POR_DEFECTO;
        const nuevo = aRgb(conv.fillStyle);
        if (nuevo.length === CANALES_RGB) rgb = nuevo;
      }
      return rgb;
    };
    Object.defineProperty(C, "eq", { get: () => `rgb(${acento().join(",")})` });
    Object.defineProperty(C, "eqSeg", { get: () => `rgba(${acento().join(",")},.36)` });
    Object.defineProperty(C, "eqSel", { get: () => `rgba(${acento().join(",")},.6)` });
  }

  let vista = null;      // última respuesta del motor (config + curvas)
  let config = null;     // copia local que se edita
  let elegida = null;    // id de la banda seleccionada
  let abierto = false;
  let enVuelo = false, pendiente = null;
  let arrastre = null;
  let frecuenciaVista = null;
  // Mezcla A→B animada (0 = suena A, 1 = suena B): la gráfica se funde al
  // ritmo de los tambores del contador.
  let mezcla = 0, mezclaHacia = 0, mezclaRaf = 0;
  const QUIETO = matchMedia("(prefers-reduced-motion: reduce)").matches;
  function mezclaAB(hacia) {
    if (hacia === mezclaHacia && !mezclaRaf) { mezcla = hacia; return; }
    mezclaHacia = hacia;
    cancelAnimationFrame(mezclaRaf);
    mezclaRaf = 0;
    if (QUIETO || !abierto) { mezcla = hacia; dibujar(); return; }
    const desde = mezcla, t0 = performance.now();
    const paso = (ahora) => {
      const k = Math.min(1, (ahora - t0) / MEZCLA_AB_MS);
      mezcla = desde + (hacia - desde) * (1 - (1 - k) ** POTENCIA_FRENADO);
      dibujarYa();
      mezclaRaf = k < 1 ? requestAnimationFrame(paso) : 0;
    };
    mezclaRaf = requestAnimationFrame(paso);
  }

  const lienzo = $("peq-lienzo");
  const ctx = lienzo.getContext("2d");

  const banda = () => config && config.bandas.find((b) => b.id === elegida);
  const limitar = (v, a, b) => Math.min(b, Math.max(a, v));
  const redondear = (v, d) => Number(v.toFixed(d));

  // ---------- Comunicación con el motor ----------

  function adoptar(v) {
    vista = v;
    frecuenciaVista = v.frecuencia_muestreo;
    if (!config) config = structuredClone(v.config);
  }

  // Envía la configuración local. Si ya hay un envío en curso se queda solo
  // con el más reciente (durante un arrastre llegan muchos).
  async function enviar(guardar) {
    if (enVuelo) {
      pendiente = { guardar: guardar || (pendiente && pendiente.guardar) };
      return;
    }
    enVuelo = true;
    try {
      adoptar(await invoke("peq_definir", { config, guardar: !!guardar }));
    } catch (e) {
      avisar(String(e));
    }
    enVuelo = false;
    if (pendiente) {
      const p = pendiente;
      pendiente = null;
      enviar(p.guardar);
    } else {
      dibujar();
      pintarPreamp();
      // Con la EQ cambiada, la vista previa de la curva a crear también.
      if (crear.abierto) previsualizarPronto();
    }
  }

  let temporizador = null;
  // Aplica ya y guarda cuando el control lleva un momento quieto.
  function cambiar() {
    enviar(false);
    clearTimeout(temporizador);
    temporizador = setTimeout(() => enviar(true), GUARDAR_MS);
    dibujar();
  }

  // ---------- Gráfica ----------

  function medidas() {
    const r = lienzo.getBoundingClientRect();
    return { ancho: r.width, alto: r.height, x0: MARGEN.izq, x1: r.width - MARGEN.der, y0: MARGEN.arr, y1: r.height - MARGEN.aba };
  }
  // Lo que se ve de la gráfica: todo, salvo con zoom (solo con la gráfica
  // ampliada). zf: frecuencias (Hz), zg: niveles (dB).
  const ZF0 = [EJE_F[0], EJE_F[1]], ZG0 = [G_MIN, G_MAX];
  let zf = [...ZF0], zg = [...ZG0];
  // Zoom a mano (solo en la ampliada): en frecuencia o en dB. Sin él, la escala de dB la pone `escalaG`.
  let zgMan = false;
  const conZoom = () => zf[0] !== ZF0[0] || zf[1] !== ZF0[1] || zgMan;
  // Escala de dB automática (NIVELES): crece al momento; encoge solo con margen (para no bailar) y nunca
  // mientras se arrastra un nodo.
  let escalaAuto = true;
  try { escalaAuto = localStorage.getItem("hifi-peq-escala") !== "0"; } catch (_) { /* sin almacenamiento */ }
  // `meq`: la medida con EQ que se dibuja en este cuadro (o null si no se ve).
  function rangoCurvas(meq) {
    let lo = 0, hi = 0;
    const ver = (v) => { if (Number.isFinite(v)) { if (v < lo) lo = v; if (v > hi) hi = v; } };
    const despl = desplazamiento();
    for (const v of vista.total_db) ver(v + despl);
    for (const b of config.bandas) if (b.activa) ver(b.ganancia_db + despl);
    if (vista.grafica_db && config.grafica && config.grafica.activa) for (const v of vista.grafica_db) ver(v + despl);
    if (ab && perfilB && perfilB.vista) {
      const vb = perfilB.vista, d = desplazamiento(vb, vb.config);
      for (const v of vb.total_db) ver(v + d);
    }
    if (meq) { for (const v of vista.medida_db) ver(v); for (const v of meq) ver(v); }
    if (vista.objetivo_db) for (const v of vista.objetivo_db) ver(v);
    return [lo, hi];
  }
  function escalaG(meq) {
    if (zgMan) return;
    if (!escalaAuto) { zg = [...ZG0]; return; }
    const [lo, hi] = rangoCurvas(meq);
    const cabe = (n, m) => lo >= n[0] + m && hi <= n[1] - m;
    let k = NIVELES.findIndex((n) => cabe(n, HOLGURA_CRECER_DB));
    if (k < 0) k = NIVELES.length - 1;
    const actual = NIVELES.findIndex((n) => n[0] === zg[0] && n[1] === zg[1]);
    if (actual >= 0 && k < actual) {
      const holgado = NIVELES.findIndex((n) => cabe(n, HOLGURA_ENCOGER_DB));
      k = arrastre || holgado < 0 ? actual : Math.min(actual, holgado);
    }
    zg = [...NIVELES[k]];
  }
  const xDeF = (f, m) => m.x0 + (Math.log(f / zf[0]) / Math.log(zf[1] / zf[0])) * (m.x1 - m.x0);
  const fDeX = (x, m) => zf[0] * Math.pow(zf[1] / zf[0], (x - m.x0) / (m.x1 - m.x0));
  const yDeDb = (db, m) => m.y0 + ((zg[1] - db) / (zg[1] - zg[0])) * (m.y1 - m.y0);
  const dbDeY = (y, m) => zg[1] - ((y - m.y0) / (m.y1 - m.y0)) * (zg[1] - zg[0]);
  // ¿Se ve este punto con el zoom actual?
  const enVista = (f, db) => enRango(f, zf[0], zf[1]) && db >= zg[0] - TOLERANCIA_VISTA_DB && db <= zg[1] + TOLERANCIA_VISTA_DB;

  function desplazamiento(respuesta = vista, ajustes = config) {
    if (!respuesta || !ajustes) return 0;
    return ajustes.preamp_auto ? respuesta.preamp_efectivo : ajustes.preamp_db;
  }

  function trazar(m, frecuencias, valores, despl) {
    ctx.beginPath();
    for (let i = 0; i < frecuencias.length; i++) {
      const x = xDeF(frecuencias[i], m);
      const y = yDeDb(limitar(valores[i] + despl, zg[0] - DESBORDE_CURVA_DB, zg[1] + DESBORDE_CURVA_DB), m);
      if (i) ctx.lineTo(x, y); else ctx.moveTo(x, y);
    }
    ctx.stroke();
  }

  // Como trazar, pero con huecos donde no hay dato (fuera de lo medido).
  function trazarConHuecos(m, frecuencias, valores) {
    ctx.beginPath();
    let abierto = false;
    for (let i = 0; i < frecuencias.length; i++) {
      const v = valores[i];
      if (v === null || v === undefined) { abierto = false; continue; }
      const x = xDeF(frecuencias[i], m);
      const y = yDeDb(limitar(v, zg[0] - DESBORDE_CURVA_DB, zg[1] + DESBORDE_CURVA_DB), m);
      if (abierto) ctx.lineTo(x, y); else ctx.moveTo(x, y);
      abierto = true;
    }
    ctx.stroke();
  }

  // La respuesta de los auriculares con lo que suena en el lado B de la
  // comparación: con la EQ del perfil B, o tal cual si B es «sin EQ». Igual
  // que la del motor: 0 dB a 1 kHz (o en el extremo de lo medido).
  function medidaConB() {
    const md = config.medida, fr = vista.frecuencias, med = vista.medida_db;
    if (!perfilB || !perfilB.vista) return med;
    const vb = perfilB.vista;
    const p = md.puntos || [];
    const ref = p.length ? limitar(REFERENCIA_MEDIDA_HZ, p[0][0], p[p.length - 1][0]) : REFERENCIA_MEDIDA_HZ;
    let iRef = fr.findIndex((f) => f >= ref);
    if (iRef < 0) iRef = fr.length - 1;
    const eqRef = valorEn(vb.frecuencias, vb.total_db, fr[iRef]);
    return med.map((v, i) => (v == null ? null : v + valorEn(vb.frecuencias, vb.total_db, fr[i]) - eqRef));
  }

  // La respuesta con EQ que se dibuja: la de A, fundida hacia la de B al
  // pasar al lado B de la comparación (lo que se ve es lo que suena).
  function medidaConEqVisible() {
    const a = vista.medida_eq_db;
    if (!ab || mezcla < MEZCLA_NULA || !vista.medida_db) return a;
    const b = medidaConB();
    return a.map((v, i) => (v == null || b[i] == null ? v ?? b[i] : v + (b[i] - v) * mezcla));
  }

  // Marcas de frecuencia: 20, 50, 100, 200… y más tupidas con zoom.
  function marcasF(m) {
    const r = zf[1] / zf[0], px = m.x1 - m.x0;
    const mult = r > MARCAS_ANCHAS_DESDE_RANGO && px < MARCAS_ANCHAS_HASTA_PX ? MARCAS_F.anchas : r > MARCAS_MEDIAS_DESDE_RANGO ? MARCAS_F.medias : MARCAS_F.finas;
    const lista = [];
    for (let d = Math.pow(10, Math.floor(Math.log10(zf[0]))); d <= zf[1]; d *= 10) {
      for (const k of mult) {
        const f = Math.round(d * k * CENTESIMAS) / CENTESIMAS;
        if (enRango(f, zf[0], zf[1])) lista.push(f);
      }
    }
    return lista;
  }

  // ---------- Inspeccionar (como el «inspect» de squig.link) ----------
  // Una línea vertical donde está el ratón, un punto pequeño en cada curva
  // (sin difuminarlas) y el nivel de cada una en esa frecuencia, con la
  // diferencia con la curva objetivo si hay una.
  const inspeccion = true;   // siempre activo al pasar el ratón por la gráfica
  let sonda = null;      // x del ratón sobre la gráfica (null: fuera)
  let curvasVisibles = [];
  const textoHz = (f) => (f >= HZ_POR_KHZ ? `${(f / HZ_POR_KHZ).toFixed(f >= KHZ_UN_DECIMAL_HZ ? 1 : 2)} kHz` : `${Math.round(f)} Hz`);
  const textoDb = (d) => `${d > SIN_SIGNO_HASTA_DB ? "+" : d < -SIN_SIGNO_HASTA_DB ? "−" : ""}${Math.abs(d).toFixed(1)}`;

  function dibujarSonda(m) {
    if (!inspeccion || sonda === null || arrastre) return;
    const x = Math.round(limitar(sonda, m.x0, m.x1)) + 0.5;
    const f = fDeX(x, m);
    ctx.save();
    ctx.strokeStyle = C.sonda;
    ctx.lineWidth = GROSOR.fino;
    ctx.setLineDash(RAYA.sonda);
    ctx.beginPath();
    ctx.moveTo(x, m.y0);
    ctx.lineTo(x, m.y1);
    ctx.stroke();
    ctx.setLineDash([]);
    const filas = [];
    for (const c of curvasVisibles) {
      const v = c.valor(f);
      if (v === null || v === undefined || !Number.isFinite(v)) continue;
      filas.push({ ...c, v });
      // Punto de 3×3 px con borde negro, encima de la curva (x ya está en el centro de un píxel).
      const y = Math.round(yDeDb(v, m));
      if (y < m.y0 - 1 || y > m.y1 + 1) continue;
      const { PUNTO_PX: P, PUNTO_INTERIOR_PX: Pi } = SONDA;
      ctx.fillStyle = C.fondo;
      ctx.fillRect(x - P / 2, y - (P - 1) / 2, P, P);
      ctx.fillStyle = c.color;
      ctx.fillRect(x - Pi / 2, y - (Pi - 1) / 2, Pi, Pi);
    }
    // El cuadro con los valores, en el lado contrario al ratón.
    const obj = filas.find((c) => c.objetivo);
    const S = SONDA, alto = S.FILA_PX;
    ctx.font = `${S.LETRA_PX}px ${FUENTE_MONO}`;
    ctx.textBaseline = "middle";
    const cab = textoHz(f);
    const anchoNombre = Math.max(ctx.measureText(cab).width, ...filas.map((c) => ctx.measureText(c.nombre).width));
    const anchoV = ctx.measureText("+00.0").width, anchoD = obj ? ctx.measureText("Δ +00.0").width + S.HUECO_DELTA_PX : 0;
    const ancho = Math.round(S.ANCHO_IZQUIERDA_PX + anchoNombre + S.HUECO_VALOR_PX + anchoV + anchoD + S.MARGEN_DERECHO_PX);
    const caja = { w: ancho, h: alto * (filas.length + 1) + S.RELLENO_ALTO_PX };
    caja.x = x > (m.x0 + m.x1) / 2 ? m.x0 + S.SEPARACION_PX : m.x1 - caja.w - S.SEPARACION_PX;
    caja.y = m.y0 + S.SEPARACION_PX;
    ctx.fillStyle = C.sondaFondo;
    ctx.fillRect(caja.x, caja.y, caja.w, caja.h);
    ctx.strokeStyle = C.eje;
    ctx.strokeRect(caja.x + 0.5, caja.y + 0.5, caja.w - 1, caja.h - 1);
    let y = caja.y + S.RELLENO_ALTO_PX / 2 + alto / 2;
    ctx.textAlign = "left";
    ctx.fillStyle = C.claw;
    ctx.fillText(cab, caja.x + S.MARGEN_PX, y + 1);
    for (const c of filas) {
      y += alto;
      ctx.fillStyle = c.color;
      ctx.fillRect(caja.x + S.MARGEN_PX, Math.round(y), S.MUESTRA_ANCHO_PX, S.MUESTRA_ALTO_PX);
      ctx.fillText(c.nombre, caja.x + S.NOMBRE_X_PX, y + 1);
      ctx.textAlign = "right";
      const xv = caja.x + S.NOMBRE_X_PX + anchoNombre + S.HUECO_VALOR_PX + anchoV;
      ctx.fillText(textoDb(c.v), xv, y + 1);
      if (obj && c !== obj) {
        ctx.fillStyle = C.dim;
        ctx.fillText(`Δ ${textoDb(c.v - obj.v)}`, xv + anchoD, y + 1);
      }
      ctx.textAlign = "left";
    }
    ctx.restore();
  }

  // Gráfica de tracker: fondo negro, rejilla punteada, tu EQ en columnas de
  // segmentos a tercios de octava (1,5 dB cada segmento) y en línea ámbar,
  // y cuadritos numerados para mover cada banda.
  // ---------- Espectro de lo que suena, de fondo (como el EQ de FL Studio) ----------
  // El motor analiza lo que llega al DAC (comando «espectro»: 240 puntos en
  // dBFS de 20 Hz a 20 kHz). Aquí se suaviza (sube rápido, cae despacio) y se
  // pinta como un relleno tenue bajo las curvas, con su propia escala: de
  // −90 dBFS abajo a 0 dBFS arriba. Tecla «Espectro» para quitarlo.
  const espF = Array.from({ length: ESP_N }, (_, i) => ESP_FMIN * Math.pow(ESP_FMAX / ESP_FMIN, i / (ESP_N - 1)));
  let espDb = null;            // nivel suavizado de cada punto
  let espVisible = true;
  try { espVisible = localStorage.getItem("hifi-peq-espectro") !== "0"; } catch (_) { /* sin almacenamiento */ }
  let espLeyendo = false, espUltimo = 0;

  function dibujarEspectro(m) {
    if (!espVisible || !espDb) return;
    const yDe = (db) => m.y1 - (limitar(db, ESP_SUELO, 0) - ESP_SUELO) / -ESP_SUELO * (m.y1 - m.y0);
    ctx.save();
    ctx.beginPath();
    ctx.rect(m.x0, m.y0, m.x1 - m.x0, m.y1 - m.y0);
    ctx.clip();
    ctx.beginPath();
    let empezado = false;
    for (let i = 0; i < ESP_N; i++) {
      const x = xDeF(espF[i], m), y = yDe(espDb[i]);
      if (!empezado) { ctx.moveTo(x, m.y1); empezado = true; }
      ctx.lineTo(x, y);
    }
    ctx.lineTo(xDeF(espF[ESP_N - 1], m), m.y1);
    ctx.closePath();
    ctx.fillStyle = C.espectro;
    ctx.fill();
    ctx.beginPath();
    for (let i = 0; i < ESP_N; i++) {
      const x = xDeF(espF[i], m), y = yDe(espDb[i]);
      if (i) ctx.lineTo(x, y); else ctx.moveTo(x, y);
    }
    ctx.strokeStyle = C.espectroLinea;
    ctx.lineWidth = GROSOR.fino;
    ctx.stroke();
    ctx.restore();
  }

  async function leerEspectro() {
    if (!abierto || !espVisible || espLeyendo || !window.ventanaVisible()) return;
    const suena = typeof estado !== "undefined" && estado && estado.reproduccion === "reproduciendo";
    const ahora = performance.now();
    const dt = Math.min(ESP_DT_MAX_S, (ahora - (espUltimo || ahora)) / MS_POR_SEGUNDO);
    espUltimo = ahora;
    let nuevo = null;
    if (suena) {
      espLeyendo = true;
      try { nuevo = await invoke("espectro"); } catch (_) { /* motor ocupado */ }
      espLeyendo = false;
    }
    if (!espDb && !(nuevo && nuevo.length)) return;
    if (!espDb) espDb = new Array(ESP_N).fill(ESP_SUELO);
    const caida = ESP_CAIDA_DB_S * dt;   // dB por lectura al caer
    let vivo = false;
    for (let i = 0; i < ESP_N; i++) {
      const v = nuevo && nuevo.length === ESP_N ? nuevo[i] : ESP_SUELO - ESP_SIN_SENAL_DB;
      espDb[i] = v > espDb[i] ? espDb[i] + (v - espDb[i]) * ESP_SUBIDA : Math.max(v, espDb[i] - caida);
      if (espDb[i] > ESP_SUELO) vivo = true;
    }
    if (!vivo) espDb = null;   // ya ha caído del todo: deja de pintar
    dibujar();
  }
  window.mientrasVisible(leerEspectro, ESPECTRO_MS);

  function mostrarEspectro(si) {
    espVisible = si;
    try { localStorage.setItem("hifi-peq-espectro", si ? "1" : "0"); } catch (_) { /* sin almacenamiento */ }
    if (!si) espDb = null;
    dibujar();
  }
  // Espectro y escala automática: en Opciones › Ecualizador › Gráfica.
  $("opcion-espectro").checked = espVisible;
  $("opcion-espectro").addEventListener("change", (e) => mostrarEspectro(e.target.checked));
  $("opcion-escala-auto").checked = escalaAuto;
  $("opcion-escala-auto").addEventListener("change", (e) => {
    escalaAuto = e.target.checked;
    try { localStorage.setItem("hifi-peq-escala", escalaAuto ? "1" : "0"); } catch (_) { /* sin almacenamiento */ }
    dibujar();
  });

  // Cada cambio (arrastre, rueda, espectro cada 40 ms, respuesta del motor…) pide un dibujo; se hace uno solo por
  // cuadro de pantalla, con lo último. `dibujarYa` dibuja en el momento (animaciones que ya van por cuadros, y al
  // cambiar de tamaño, para que no se vea un cuadro estirado).
  let dibujoPedido = 0;
  function dibujar() {
    if (!dibujoPedido) dibujoPedido = requestAnimationFrame(() => { dibujoPedido = 0; dibujarAhora(); });
  }
  function dibujarYa() {
    cancelAnimationFrame(dibujoPedido);
    dibujoPedido = 0;
    dibujarAhora();
  }

  // Lo fijo de la gráfica (rejilla, números de los ejes y segmentos apagados) solo cambia con el tamaño, la escala
  // de dB o el zoom: se pinta en un lienzo aparte y cada cuadro lo copia.
  const fondo = document.createElement("canvas"), gFondo = fondo.getContext("2d");
  let claveFondo = "";
  const fuenteGrafica = (m) => `${m.ancho < GRAFICA_ESTRECHA_PX ? LETRA_GRAFICA_ESTRECHA_PX : LETRA_GRAFICA_PX}px ${FUENTE_MONO}`;
  // Columnas de segmentos (sin zoom: con zoom estorban para afinar).
  function columnas(m) {
    const N = conZoom() ? 0 : COLUMNAS, anchoCol = (m.x1 - m.x0) / N, seg = ((m.y1 - m.y0) / (zg[1] - zg[0])) * DB_POR_SEGMENTO;
    return { N, anchoCol, seg, y0: yDeDb(0, m), w: Math.max(ANCHO_MIN_SEGMENTO_PX, Math.round(anchoCol) - HUECO_SEGMENTO_PX), h: Math.max(1, Math.round(seg) - HUECO_SEGMENTO_PX) };
  }
  function pintarFondo(m, escala) {
    const g = gFondo;
    fondo.width = lienzo.width;   // (también lo borra)
    fondo.height = lienzo.height;
    g.setTransform(escala, 0, 0, escala, 0, 0);
    g.font = fuenteGrafica(m);
    g.lineWidth = GROSOR.fino;
    g.textBaseline = "middle";

    // Rejilla: cada 3 dB con número cada 6 (más fina con zoom, para que
    // queden unas 6 a 14 líneas a la vista).
    g.textAlign = "right";
    const spanG = zg[1] - zg[0], altoPx = m.y1 - m.y0;
    const lineas = Math.max(LINEAS_REJILLA_MIN, Math.min(LINEAS_REJILLA_MAX, altoPx / PX_POR_LINEA_REJILLA));
    const pasoG = PASOS_REJILLA_DB.find((p) => spanG / p <= lineas) || PASOS_REJILLA_DB[PASOS_REJILLA_DB.length - 1];
    const cadaG = pasoG * 2;   // número en una línea sí y otra no
    for (let k = Math.ceil(zg[0] / pasoG - EPSILON); k * pasoG <= zg[1] + EPSILON; k++) {
      const db = Math.round(k * pasoG * DECIMAS) / DECIMAS;
      const y = Math.round(yDeDb(db, m)) + 0.5;
      g.strokeStyle = db === 0 ? C.cero : C.rejilla;
      g.setLineDash(db === 0 ? [] : RAYA.rejilla);
      g.beginPath();
      g.moveTo(m.x0, y);
      g.lineTo(m.x1, y);
      g.stroke();
      if (Math.abs(db / cadaG - Math.round(db / cadaG)) < EPSILON_MULTIPLO) {
        g.fillStyle = db === 0 ? C.dim : C.eje;
        g.fillText(`${db > 0 ? "+" : ""}${pasoG < 1 ? db.toFixed(1) : db}`, m.x0 - ROTULO_DB_DX, limitar(y, m.y0 + ROTULO_DB_MARGEN, m.y1 - ROTULO_DB_MARGEN));
      }
    }
    g.setLineDash([]);
    g.textAlign = "center";
    let ultimaX = -Infinity;
    for (const f of marcasF(m)) {
      const x = Math.round(xDeF(f, m)) + 0.5;
      g.strokeStyle = C.rejilla;
      g.beginPath();
      g.moveTo(x, m.y0);
      g.lineTo(x, m.y1);
      g.stroke();
      const t = f >= HZ_POR_KHZ ? `${+(f / HZ_POR_KHZ).toFixed(2)}K` : String(+f.toFixed(1));
      const xt = limitar(x, m.x0 + ROTULO_F_MARGEN_IZQ, m.x1 - ROTULO_F_MARGEN_DER);
      if (xt - ultimaX >= g.measureText(t).width + ROTULO_F_HUECO) {
        g.fillStyle = C.eje;
        g.fillText(t, xt, m.alto - MARGEN.aba / 2 + 1);
        ultimaX = xt;
      }
    }

    // Los segmentos apagados de las columnas.
    const { N, anchoCol, seg, y0, w, h } = columnas(m);
    g.save();
    g.beginPath();
    g.rect(m.x0, m.y0, m.x1 - m.x0, m.y1 - m.y0);
    g.clip();
    g.fillStyle = C.segOff;
    for (let i = 0; i < N; i++) {
      const x = Math.round(m.x0 + i * anchoCol + 1);
      for (let k = 0; k < zg[1] / DB_POR_SEGMENTO - EPSILON_MULTIPLO; k++) g.fillRect(x, Math.round(y0 - (k + 1) * seg) + 1, w, h);
      for (let k = 0; k < -zg[0] / DB_POR_SEGMENTO - EPSILON_MULTIPLO; k++) g.fillRect(x, Math.round(y0 + k * seg) + 1, w, h);
    }
    g.restore();
  }

  let infoVista = "";
  function dibujarAhora() {
    if (!abierto || !vista || !config) return;
    const escala = window.devicePixelRatio || 1;
    const m = medidas();
    if (!m.ancho || !m.alto) return;
    if (lienzo.width !== Math.round(m.ancho * escala) || lienzo.height !== Math.round(m.alto * escala)) {
      lienzo.width = Math.round(m.ancho * escala);
      lienzo.height = Math.round(m.alto * escala);
    }
    // La medida con EQ que se ve (la de A fundida hacia B en la comparación): una vez por cuadro.
    const meq = vista.medida_db && config.medida && config.medida.visible ? medidaConEqVisible() : null;
    escalaG(meq);
    const clave = [lienzo.width, lienzo.height, escala, m.ancho, m.alto, zf, zg, conZoom()].join("|");
    if (clave !== claveFondo) {
      claveFondo = clave;
      pintarFondo(m, escala);
    }
    ctx.setTransform(escala, 0, 0, escala, 0, 0);
    ctx.fillStyle = C.fondo;
    ctx.fillRect(0, 0, m.ancho, m.alto);
    dibujarEspectro(m);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(fondo, 0, 0);
    ctx.setTransform(escala, 0, 0, escala, 0, 0);
    const fuente = fuenteGrafica(m);
    ctx.font = fuente;
    ctx.lineWidth = GROSOR.fino;
    ctx.textBaseline = "middle";

    // Apagado, o escuchando el lado B de la comparación: tu EQ, tenue.
    const vivo = config.activado && !(ab && ab.lado === "b");
    const despl = desplazamiento();
    ctx.save();
    ctx.beginPath();
    ctx.rect(m.x0, m.y0, m.x1 - m.x0, m.y1 - m.y0);
    ctx.clip();

    // Los segmentos encendidos de las columnas (los apagados están en el fondo).
    const { N, anchoCol, seg, y0, w, h } = columnas(m);
    ctx.fillStyle = C.eqSeg;
    ctx.globalAlpha = vivo ? 1 : ALFA_EQ_APAGADA;
    for (let i = 0; i < N; i++) {
      const f = EJE_F[0] * Math.pow(EJE_F[1] / EJE_F[0], (i + 0.5) / N);
      const d = limitar(valorEn(vista.frecuencias, vista.total_db, f) + despl, zg[0], zg[1]);
      const n = Math.floor(Math.abs(d) / DB_POR_SEGMENTO + SEGMENTO_SE_ENCIENDE);
      const x = Math.round(m.x0 + i * anchoCol + 1);
      for (let k = 0; k < n; k++) ctx.fillRect(x, Math.round(d > 0 ? y0 - (k + 1) * seg : y0 + k * seg) + 1, w, h);
    }
    ctx.globalAlpha = 1;

    const linea = (color, ancho, raya, pintar) => {
      ctx.strokeStyle = color;
      ctx.lineWidth = ancho;
      ctx.setLineDash(raya || []);
      pintar();
      ctx.setLineDash([]);
    };
    ctx.lineJoin = "miter";
    // Respuesta de los auriculares: la medida (tenue, punteada) y con tu EQ
    // (crema), las dos a 0 dB en 1 kHz.
    // Con la comparación en B, la de «con EQ» pasa a ser la de B.
    const fr = vista.frecuencias;
    const curvas = [];
    if (meq) {
      linea(C.dim, GROSOR.fino, RAYA.medida, () => trazarConHuecos(m, fr, vista.medida_db));
      linea(C.ink, GROSOR.curva, null, () => trazarConHuecos(m, fr, meq));
      const conB = ab && mezcla > UMBRAL_PERFIL_B;
      curvas.push({ nombre: conB ? (perfilB ? "Auric. + B" : "Auric. sin EQ") : "Auric. + EQ", color: C.ink, valor: (f) => valorConHuecos(fr, meq, f) });
      curvas.push({ nombre: "Auriculares", color: C.dim, valor: (f) => valorConHuecos(fr, vista.medida_db, f) });
    }
    // Curva objetivo: verde y discontinua.
    if (vista.objetivo_db) {
      linea(C.tgt, GROSOR.curva, RAYA.objetivo, () => trazarConHuecos(m, fr, vista.objetivo_db));
      curvas.push({ nombre: "Objetivo", color: C.tgt, objetivo: true, valor: (f) => valorConHuecos(fr, vista.objetivo_db, f) });
    }
    // Perfil B de la comparación: azul y discontinuo.
    if (ab && perfilB && perfilB.vista) {
      const vb = perfilB.vista;
      ctx.globalAlpha = ALFA_B_MIN + (1 - ALFA_B_MIN) * mezcla;
      const despB = desplazamiento(vb, vb.config);
      linea(C.b, GROSOR.curva, RAYA.b, () => trazar(m, vb.frecuencias, vb.total_db, despB));
      ctx.globalAlpha = 1;
      curvas.push({ nombre: "Filtros B", color: C.b, valor: (f) => valorEn(vb.frecuencias, vb.total_db, f) + despB });
    } else if (ab && mezcla > MEZCLA_VISIBLE) {
      // B «sin EQ»: una recta en 0 dB que entra al pasar a B.
      ctx.globalAlpha = mezcla;
      const y0r = Math.round(yDeDb(0, m)) + 0.5;
      linea(C.b, GROSOR.curva, RAYA.b, () => { ctx.beginPath(); ctx.moveTo(m.x0, y0r); ctx.lineTo(m.x1, y0r); ctx.stroke(); });
      ctx.globalAlpha = 1;
    }
    const alfa = config.activado ? 1 - ATENUAR_A_EN_B * mezcla : ALFA_EQ_DESACTIVADA;
    ctx.globalAlpha = alfa;
    // Curva gráfica (FIR), violeta y discontinua.
    if (vista.grafica_db && config.grafica && config.grafica.activa) {
      linea(C.gr, GROSOR.curva, RAYA.grafica, () => trazar(m, fr, vista.grafica_db, despl));
      curvas.push({ nombre: "Gráfica", color: C.gr, valor: (f) => valorEn(fr, vista.grafica_db, f) + despl });
    }
    // La banda elegida, sola y tenue, para ver qué toca.
    const i = config.bandas.findIndex((b) => b.id === elegida);
    if (i >= 0 && config.bandas[i].activa && vista.config.bandas.length === config.bandas.length && vista.bandas_db[i]) {
      linea(C.eqSel, GROSOR.fino, RAYA.elegida, () => trazar(m, vista.frecuencias, vista.bandas_db[i], despl));
    }
    // Tu EQ (lo que suman los filtros), translúcida para que se lean las
    // curvas de debajo.
    ctx.globalAlpha = alfa * ALFA_CURVA_EQ;
    linea(C.eq, GROSOR.eq, null, () => trazar(m, fr, vista.total_db, despl));
    ctx.globalAlpha = 1;
    curvas.unshift({ nombre: ab ? "Filtros A" : "Filtros", color: C.eq, valor: (f) => valorEn(fr, vista.total_db, f) + despl });
    curvasVisibles = curvas;
    ctx.restore();

    // Cuadritos numerados.
    ctx.font = fuente;
    ctx.textAlign = "center";
    ctx.lineWidth = GROSOR.fino;
    const s = NODO_LADO_PX;
    config.bandas.forEach((b, n) => {
      const gv = (b.activa ? b.ganancia_db : 0) + despl;
      if (conZoom() && !enVista(b.frecuencia, gv)) return;
      const x = Math.round(xDeF(limitar(b.frecuencia, EJE_F[0], EJE_F[1]), m));
      const y = Math.round(yDeDb(limitar(gv, zg[0] + MARGEN_NODO_DB, zg[1] - MARGEN_NODO_DB), m));
      const yo = b.id === elegida;
      ctx.globalAlpha = vivo || yo ? 1 : ALFA_NODO_APAGADO;
      ctx.fillStyle = yo ? C.eq : C.fondo;
      ctx.fillRect(x - s / 2, y - s / 2, s, s);
      ctx.strokeStyle = yo ? C.eq : b.activa ? C.eq : C.off;
      ctx.strokeRect(x - s / 2 + 0.5, y - s / 2 + 0.5, s - 1, s - 1);
      ctx.fillStyle = yo ? C.fondo : b.activa ? C.eq : C.offTx;
      ctx.fillText(String(n + 1), x + 0.5, y + 1);
    });
    ctx.globalAlpha = 1;

    dibujarSonda(m);

    const khz = vista.frecuencia_muestreo / HZ_POR_KHZ;
    const info = `Respuesta real de los filtros a ${Number.isInteger(khz) ? khz : khz.toFixed(1)} kHz`;
    if (info !== infoVista) $("peq-info").textContent = infoVista = info;
  }
  // La fuente de la gráfica puede llegar después del primer dibujo (y el fondo guardado lleva los números).
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(() => { claveFondo = ""; dibujar(); });

  function nodoEn(px, py) {
    const m = medidas();
    const despl = desplazamiento();
    let mejor = null, distancia = RADIO_AGARRE_PX;
    for (const b of config.bandas) {
      const gv = (b.activa ? b.ganancia_db : 0) + despl;
      if (conZoom() && !enVista(b.frecuencia, gv)) continue;
      const x = xDeF(limitar(b.frecuencia, EJE_F[0], EJE_F[1]), m);
      const y = yDeDb(limitar(gv, zg[0] + MARGEN_NODO_DB, zg[1] - MARGEN_NODO_DB), m);
      const d = Math.max(Math.abs(px - x), Math.abs(py - y)) * ESCALA_DISTANCIA_NODO;
      // Si hay varios nodos encima, gana el seleccionado.
      if (d < distancia || (d === distancia && b.id === elegida)) {
        mejor = b;
        distancia = d;
      }
    }
    return mejor;
  }

  function posicion(e) {
    const r = lienzo.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  lienzo.addEventListener("pointerdown", (e) => {
    if (!config) return;
    const [x, y] = posicion(e);
    const b = nodoEn(x, y);
    if (!b) {
      // Gráfica ampliada con zoom: arrastrar el fondo la mueve.
      if (maxi && conZoom() && e.button === 0) {
        paneo = { x, y, zf: [...zf], zg: [...zg], m: medidas() };
        lienzo.setPointerCapture(e.pointerId);
        lienzo.style.cursor = "grabbing";
      }
      return;
    }
    elegir(b.id);
    arrastre = { id: b.id, ...ancla(x, y, b, e.shiftKey) };
    lienzo.setPointerCapture(e.pointerId);
  });
  lienzo.addEventListener("pointermove", (e) => {
    const [x, y] = posicion(e);
    if (paneo) {
      const pm = paneo.m;
      const k = Math.log(paneo.zf[1] / paneo.zf[0]) * (x - paneo.x) / (pm.x1 - pm.x0);
      ponerZoomF(paneo.zf[0] * Math.exp(-k), paneo.zf[1] * Math.exp(-k), true);
      const d = (paneo.zg[1] - paneo.zg[0]) * (y - paneo.y) / (pm.y1 - pm.y0);
      ponerZoomG(paneo.zg[0] + d, paneo.zg[1] + d);
      if (inspeccion) sonda = x;
      dibujar();
      return;
    }
    if (inspeccion) {
      sonda = x;
      if (!arrastre) dibujar();
    }
    if (!arrastre) {
      lienzo.style.cursor = config && nodoEn(x, y) ? "grab" : "crosshair";
      return;
    }
    const b = banda();
    if (!b) return;
    // Desde donde se agarró (sin salto): con Mayús, a una décima de la velocidad. Si cambia Mayús o la
    // escala de dB, se vuelve a anclar donde está, para que el nodo no salte.
    const fino = e.shiftKey;
    if (fino !== arrastre.fino || zg.join() !== arrastre.zg) Object.assign(arrastre, ancla(x, y, b, fino));
    const m = medidas(), k = fino ? ARRASTRE_FINO : 1;
    const lf = Math.log(arrastre.f) + ((x - arrastre.x) * k * Math.log(zf[1] / zf[0])) / (m.x1 - m.x0);
    b.frecuencia = redondearF(limitar(Math.exp(lf), F_MIN, F_MAX));
    b.ganancia_db = redondear(limitar(arrastre.g - ((y - arrastre.y) * k * (zg[1] - zg[0])) / (m.y1 - m.y0), G_MIN, G_MAX), 1);
    b.activa = true;
    pintarControles();
    cambiar();
  });
  function ancla(x, y, b, fino) {
    return { x, y, f: limitar(b.frecuencia, F_MIN, F_MAX), g: b.activa ? b.ganancia_db : 0, fino, zg: zg.join() };
  }
  const soltar = () => {
    if (paneo) {
      paneo = null;
      lienzo.style.cursor = "crosshair";
    }
    if (arrastre) {
      arrastre = null;
      enviar(true);
      dibujar(); // la escala ya puede encoger
    }
  };
  lienzo.addEventListener("pointerup", soltar);
  lienzo.addEventListener("pointerleave", () => {
    if (sonda === null || arrastre) return;
    sonda = null;
    dibujar();
  });
  lienzo.addEventListener("pointercancel", soltar);
  lienzo.addEventListener("dblclick", (e) => {
    if (!config) return;
    const [x, y] = posicion(e);
    if (nodoEn(x, y)) return;
    const m = medidas();
    agregar(redondearF(limitar(fDeX(x, m), F_MIN, F_MAX)), redondear(limitar(dbDeY(y, m) - desplazamiento(), G_MIN, G_MAX), 1));
  });
  // Rueda sobre un nodo: Q.
  lienzo.addEventListener("wheel", (e) => {
    if (!config) return;
    const [x, y] = posicion(e);
    const b = nodoEn(x, y);
    if (!b) {
      // Gráfica ampliada: la rueda hace zoom donde está el ratón (Mayús o
      // Ctrl: en dB).
      if (!maxi) return;
      e.preventDefault();
      const factor = Math.pow(ZOOM_RUEDA, Math.sign(e.deltaY || e.deltaX));
      const m = medidas();
      if (e.shiftKey || e.ctrlKey) zoomG(factor, dbDeY(y, m));
      else zoomF(factor, fDeX(x, m));
      return;
    }
    e.preventDefault();
    elegir(b.id);
    b.q = redondear(limitar(b.q * Math.pow(FACTOR_Q_PASO, e.deltaY < 0 ? 1 : -1), Q_MIN, qMax(b)), 2);
    pintarControles();
    cambiar();
  }, { passive: false });

  // ---------- Gráfica ampliada y zoom ----------
  // Solo la gráfica y las bandas, a toda la ventana, para ecualizar a ojo.
  // Con zoom (rueda, Mayús+rueda o los botones) y arrastrando el fondo.
  let maxi = false;
  let paneo = null;
  function ponerZoomF(a, b, mover) {
    const r = Math.max(b / a, ZOOM_F_MIN_RANGO);
    if (r >= ZF0[1] / ZF0[0]) { zf = [...ZF0]; return; }
    if (mover) {
      // Al mover se conserva el ancho.
      if (a < ZF0[0]) { a = ZF0[0]; b = a * r; }
      if (b > ZF0[1]) { b = ZF0[1]; a = b / r; }
    } else {
      a = Math.max(a, ZF0[0]);
      b = Math.min(Math.max(b, a * ZOOM_F_MIN_RANGO), ZF0[1]);
      if (b / a < ZOOM_F_MIN_RANGO) a = b / ZOOM_F_MIN_RANGO;
    }
    zf = [a, b];
  }
  function ponerZoomG(a, b) {
    zgMan = true;
    const span = Math.max(b - a, ZOOM_G_MIN_DB);
    if (span >= ZG_LIM[1] - ZG_LIM[0]) { zg = [...ZG_LIM]; return; }
    // Dentro de los límites, conservando el alto.
    if (a < ZG_LIM[0]) a = ZG_LIM[0];
    if (a + span > ZG_LIM[1]) a = ZG_LIM[1] - span;
    zg = [Math.round(a * CENTESIMAS) / CENTESIMAS, Math.round((a + span) * CENTESIMAS) / CENTESIMAS];
  }
  function zoomF(factor, centro) {
    centro = limitar(centro, zf[0], zf[1]);
    const l0 = Math.log(centro);
    ponerZoomF(Math.exp(l0 - (l0 - Math.log(zf[0])) * factor), Math.exp(l0 + (Math.log(zf[1]) - l0) * factor), false);
    pintarZoom();
  }
  function zoomG(factor, centro) {
    centro = limitar(centro, zg[0], zg[1]);
    ponerZoomG(centro - (centro - zg[0]) * factor, centro + (zg[1] - centro) * factor);
    pintarZoom();
  }
  function sinZoom() {
    zf = [...ZF0];
    zgMan = false;
    pintarZoom();
  }
  function pintarZoom() {
    const f = (v) => (v >= HZ_POR_KHZ ? `${+(v / HZ_POR_KHZ).toFixed(v >= KHZ_UN_DECIMAL_HZ ? 1 : 2)}K` : String(Math.round(v)));
    $("peq-zoom-texto").textContent = conZoom() ? `${f(zf[0])}–${f(zf[1])} Hz · ${+(zg[1] - zg[0]).toFixed(1)} dB` : "Sin zoom";
    $("peq-zoom-0").disabled = !conZoom();
    dibujar();
  }
  // Pone o quita la gráfica ampliada. Devuelve si cambió algo.
  function ampliar(si) {
    if (si === maxi) return false;
    maxi = si;
    paneo = null;
    $("peq").classList.toggle("maxi", si);
    $("win").classList.toggle("peq-max", si);
    $("peq-ampliar").setAttribute("aria-pressed", String(si));
    if (!si) sinZoom();
    else pintarZoom();
    return true;
  }
  $("peq-ampliar").addEventListener("click", () => ampliar(!maxi));
  $("peq-restaurar").addEventListener("click", () => ampliar(false));
  $("peq-zoom-0").addEventListener("click", sinZoom);
  for (const [id, fn] of [["peq-zoomf-mas", () => zoomF(1 / ZOOM_BOTON, Math.sqrt(zf[0] * zf[1]))], ["peq-zoomf-menos", () => zoomF(ZOOM_BOTON, Math.sqrt(zf[0] * zf[1]))],
    ["peq-zoomg-mas", () => zoomG(1 / ZOOM_BOTON, (zg[0] + zg[1]) / 2)], ["peq-zoomg-menos", () => zoomG(ZOOM_BOTON, (zg[0] + zg[1]) / 2)]]) {
    $(id).addEventListener("click", fn);
  }
  // Escape con la gráfica ampliada: vuelve a la vista normal (consola.js).
  window.peqMaxi = (si) => ampliar(si);

  // ---------- Bandas ----------

  function agregar(frecuencia = F_NUEVA_BANDA_HZ, ganancia = 0) {
    // Sin perfil cargado, la primera banda crea uno: antes se le pone nombre, para que quede guardado.
    if (!nombreEq && !config.bandas.length) return pedirNombre("crear", { frecuencia, ganancia_db: ganancia });
    if (config.bandas.length >= MAX_BANDAS) return avisar(`El máximo son ${MAX_BANDAS} bandas`);
    const id = config.bandas.reduce((m, b) => Math.max(m, b.id), 0) + 1;
    config.bandas.push({ id, ...PREDETERMINADO, frecuencia, ganancia_db: ganancia, activa: true });
    elegir(id);
    cambiar();
  }

  async function quitar() {
    const i = config.bandas.findIndex((b) => b.id === elegida);
    if (i < 0) return;
    const ok = await aplicarSeguro("Quitar la banda", (n) => n.bandas.splice(i, 1));
    if (!ok) return;
    const cerca = config.bandas[Math.min(i, config.bandas.length - 1)];
    elegir(cerca ? cerca.id : null);
  }

  function elegir(id) {
    elegida = id;
    pintarControles();
    dibujar();
  }

  $("peq-mas").addEventListener("click", (e) => {
    e.stopPropagation(); // si no, el clic cierra el menú Perfil que abre la primera banda para pedir el nombre
    agregar();
  });
  // Doble clic en lo vacío del menú Bandas: una banda nueva, como en la gráfica. No en sus controles, ni en las filas, ni
  // en los ajustes (ahí el doble clic devuelve cada uno a su valor de banda nueva).
  const menuBandas = document.querySelector("#peq .p-bandas");
  const enLoVacio = (e) => !e.target.closest("button, input, select, label, .row, .ed");
  const itemsBandas = menuBandas.querySelector(".mb-items");
  itemsBandas.addEventListener("mousedown", (e) => { if (e.detail > 1 && enLoVacio(e)) e.preventDefault(); }); // sin seleccionar texto
  itemsBandas.addEventListener("dblclick", (e) => {
    if (config && enLoVacio(e)) agregar();
  });
  // Ordenar por frecuencia (de grave a agudo). Los filtros van en serie, así que el orden no cambia el sonido.
  function ordenarBandas() {
    if (!config || config.bandas.length < 2) return;
    const antes = config.bandas.map((b) => b.id).join(",");
    config.bandas.sort((a, b) => a.frecuencia - b.frecuencia);
    if (config.bandas.map((b) => b.id).join(",") === antes) return avisar("Las bandas ya están ordenadas por frecuencia");
    pintarControles();
    dibujar();
    cambiar();
  }
  for (const [id, d] of [["peq-ed-ant", -1], ["peq-ed-sig", 1]]) {
    $(id).addEventListener("click", () => {
      const i = config.bandas.findIndex((b) => b.id === elegida);
      const n = config.bandas[limitar(i + d, 0, config.bandas.length - 1)];
      if (n) elegir(n.id);
    });
  }
  $("peq-menos").addEventListener("click", quitar);

  // ---------- Lista de bandas (la elegida se abre ahí mismo) ----------

  const editor = $("peq-banda");
  const textoFCorto = (f) => (f >= HZ_POR_KHZ ? (f / HZ_POR_KHZ).toFixed(f >= KHZ_UN_DECIMAL_HZ ? 1 : 2).replace(/\.?0+$/, "") + "K" : textoF(f));
  const textoG = (g) => (g > 0 ? "+" : g < 0 ? "−" : "") + Math.abs(g).toFixed(1);
  const celdas = (b) => [textoFCorto(b.frecuencia), textoG(b.ganancia_db), b.q.toFixed(2)];
  let formaLista = "";
  function pintarLista() {
    const lista = $("peq-bandas");
    const bandas = config.bandas;
    lista.hidden = !bandas.length;
    // lo que obliga a rehacer las filas; encendida/apagada se cambia en su sitio (así el testigo se extingue con el fósforo)
    const forma = bandas.map((b) => `${b.id}${b.tipo}`).join(",") + ":" + elegida;
    if (forma !== formaLista) {
      formaLista = forma;
      lista.innerHTML =
        `<div class="row head"><span aria-hidden="true">Nº</span><span aria-hidden="true">Estado</span><span aria-hidden="true">Forma</span>` +
        `<span class="frec"><button class="ordenar" type="button" data-ordenar title="Ordenar las bandas por frecuencia, de la más grave a la más aguda (no cambia cómo suena)" aria-label="Ordenar por frecuencia">` +
        `<svg viewBox="0 0 7 9" aria-hidden="true"><path d="M3 0h1v6h2v1H5v1H4v1H3V8H2V7H1V6h2z"/></svg></button><span aria-hidden="true">Frec</span></span>` +
        `<span aria-hidden="true">Gan</span><span aria-hidden="true">Q</span></div>` +
        bandas
          .map((b, i) => {
            const yo = b.id === elegida;
            return `<button class="row${yo ? " sel" : ""}${b.activa ? "" : " off"}" role="option" aria-selected="${yo}" aria-expanded="${yo}" data-id="${b.id}">` +
              `<span>${String(i + 1).padStart(2, "0")}</span><span class="onoff pulsable${b.activa ? " on" : ""}" data-on="${b.id}" title="${b.activa ? "Encendida: pulsa para apagar esta banda" : "Apagada: pulsa para encenderla"}"></span>` +
              `<span class="ty"><svg viewBox="0 0 14 8" aria-hidden="true"><polyline points="${ICONO_TIPO[b.tipo]}"/></svg><span>${NOMBRE_TIPO[b.tipo]}</span></span>` +
              celdas(b).map((c) => `<span class="v">${c}</span>`).join("") + `</button>`;
          })
          .join("");
    } else {
      for (const fila of lista.querySelectorAll(".row[data-id]")) {
        const b = bandas.find((x) => String(x.id) === fila.dataset.id);
        if (!b) continue;
        const c = celdas(b);
        fila.querySelectorAll(".v").forEach((v, k) => { if (v.textContent !== c[k]) v.textContent = c[k]; });
        fila.classList.toggle("off", !b.activa);
        const testigo = fila.querySelector(".onoff");
        testigo.classList.toggle("on", b.activa);
        testigo.title = b.activa ? "Encendida: pulsa para apagar esta banda" : "Apagada: pulsa para encenderla";
      }
    }
  }
  $("peq-bandas").addEventListener("click", (e) => {
    if (!config || e.target.closest(".ed")) return;
    if (e.target.closest("[data-ordenar]")) return ordenarBandas();
    const testigo = e.target.closest("[data-on]");
    if (testigo) {
      const id = Number(testigo.dataset.on);
      const b = config.bandas.find((x) => x.id === id);
      if (b) aplicarSeguro(b.activa ? "Desactivar la banda" : "Activar la banda", (n) => { const x = n.bandas.find((y) => y.id === id); x.activa = !x.activa; });
      return;
    }
    const fila = e.target.closest(".row[data-id]");
    if (fila) elegir(Number(fila.dataset.id));
  });
  // Flechas arriba/abajo: otra banda.
  $("peq-bandas").addEventListener("keydown", (e) => {
    if (!config || (e.key !== "ArrowUp" && e.key !== "ArrowDown") || !e.target.closest(".row[data-id]")) return;
    e.preventDefault();
    const i = config.bandas.findIndex((b) => b.id === elegida);
    const n = config.bandas[limitar(i + (e.key === "ArrowDown" ? 1 : -1), 0, config.bandas.length - 1)];
    if (!n) return;
    elegir(n.id);
    const f = $("peq-bandas").querySelector(`.row[data-id="${n.id}"]`);
    if (f) f.focus();
  });

  // ---------- Controles de la banda ----------

  const aLog = (v, min, max) => Math.round((Math.log(v / min) / Math.log(max / min)) * PASOS_DESLIZADOR_LOG);
  const deLog = (p, min, max) => min * Math.pow(max / min, p / PASOS_DESLIZADOR_LOG);

  // Relleno de las barras de segmentos; la de ganancia sale del 0.
  function relleno(entrada) {
    const min = Number(entrada.min), max = Number(entrada.max);
    const p = limitar(((entrada.value - min) / (max - min)) * POR_CIENTO, 0, POR_CIENTO);
    entrada.style.setProperty("--p", `${p}%`);
    if (entrada.classList.contains("centro")) {
      const cero = limitar(((0 - min) / (max - min)) * POR_CIENTO, 0, POR_CIENTO);
      entrada.style.setProperty("--cero", `${cero}%`);
      entrada.style.setProperty("--desde", `${Math.min(p, cero)}%`);
      entrada.style.setProperty("--ancho", `${Math.abs(p - cero)}%`);
    }
  }

  function pintarControles() {
    if (!config) return;
    const b = banda();
    const hay = config.bandas.length > 0;
    menuBandas.classList.toggle("vacia", !hay);
    $("peq-sin-banda").textContent = hay ? TEXTO_SIN_BANDA.ninguna_elegida : TEXTO_SIN_BANDA.sin_bandas;
    editor.hidden = !b;
    $("peq-menos").disabled = !b;
    pintarLista();
    pintarCabecera();
    if (!b) return;
    const i = config.bandas.indexOf(b), n = config.bandas.length;
    $("peq-ed-nombre").innerHTML = `Banda <b>${String(i + 1).padStart(2, "0")}</b> de ${n}`;
    $("peq-ed-ant").disabled = i <= 0;
    $("peq-ed-sig").disabled = i >= n - 1;
    const poner = (id, v) => { if (document.activeElement !== $(id)) $(id).value = v; };
    $("peq-f").value = aLog(limitar(b.frecuencia, F_MIN, F_MAX), F_MIN, F_MAX);
    poner("peq-f-num", redondear(b.frecuencia, 2));
    $("peq-g").value = b.ganancia_db;
    poner("peq-g-num", redondear(b.ganancia_db, 2));
    $("peq-q").value = aLog(limitar(b.q, Q_MIN, Q_MAX), Q_MIN, Q_MAX);
    poner("peq-q-num", redondear(b.q, DECIMALES_Q));
    $("peq-q-num").max = String(qMax(b));
    for (const boton of $("peq-tipos").children) boton.setAttribute("aria-pressed", String(boton.dataset.tipo === b.tipo));
    ["peq-f", "peq-g", "peq-q"].forEach((id) => relleno($(id)));
  }

  function pintarGrafica() {
    const g = config && config.grafica;
    $("peq-fila-grafica").hidden = !g;
    if (!g) return;
    $("peq-grafica-nombre").textContent = g.nombre || "importada";
    $("peq-grafica-detalle").textContent = `${g.puntos.length} puntos · FIR de fase mínima`;
    $("peq-grafica-activa").checked = g.activa;
  }

  // «HMS II.3» o «Zero 1.5» no son extensiones: solo se quitan las de
  // los archivos de medida.
  const sinExtension = (n) => n.replace(/\.(txt|csv|frd|dat)$/i, "");

  function pintarMedida() {
    pintarCrear();
    const md = config && config.medida;
    $("peq-fila-medida").hidden = !md;
    $("peq-medida-quitar").hidden = !md;
    $("peq-medida-exportar").hidden = !md;
    $("peq-medida-nombre").textContent = md ? sinExtension(md.nombre || "medida") : "Elegir medida…";
    if (!md) return;
    $("peq-medida-detalle").textContent = "0 dB a 1 kHz";
    $("peq-medida-visible").checked = md.visible;
  }

  // ---------- Curva objetivo ----------

  let objetivos = { elegida: null, curvas: [] };
  const IMPORTAR_OBJETIVO = "__importar__";

  // Para los dos selectores de curvas (Objetivo y «Ecualizar una curva»): una opción, y las curvas en dos grupos.
  const opcion = (valor, texto) => {
    const o = document.createElement("option");
    o.value = valor;
    o.textContent = texto;
    return o;
  };
  function gruposCurvas(sel, incluidas, importadas) {
    for (const [titulo, integrada] of [[incluidas, true], [importadas, false]]) {
      const lista = objetivos.curvas.filter((c) => !!c.integrada === integrada);
      if (!lista.length) continue;
      const g = document.createElement("optgroup");
      g.label = titulo;
      lista.forEach((c) => g.append(opcion(c.id, c.nombre)));
      sel.append(g);
    }
  }

  function pintarObjetivo() {
    const sel = $("peq-objetivo");
    sel.replaceChildren(opcion("", "Ninguna · elegir curva…"));
    gruposCurvas(sel, "Incluidas", "Importadas");
    sel.append(opcion(IMPORTAR_OBJETIVO, "Importar curva objetivo…"));
    const actual = objetivos.curvas.find((c) => c.id === objetivos.elegida);
    sel.value = actual ? actual.id : "";
    const detalle = $("peq-objetivo-detalle");
    if (actual) {
      detalle.textContent = actual.equipo ? `Para medidas en ${actual.equipo}` : actual.fuente;
      detalle.title = [actual.equipo && `Definida para el equipo de medida ${actual.equipo}.`, `Fuente: ${actual.fuente}.`, "0 dB a 1 kHz, como la medida."].filter(Boolean).join(" ");
    } else {
      detalle.textContent = "";
      detalle.title = "";
    }
    $("peq-objetivo-borrar").hidden = !actual || actual.integrada;
    $("peq-fila-objetivo").classList.toggle("on", !!actual);
    pintarCrear();
    if (edicion.abierto) pintarBasesEditar();
  }

  async function cargarObjetivos() {
    try {
      objetivos = await invoke("objetivos_lista");
    } catch (e) {
      avisar(String(e));
    }
    pintarObjetivo();
  }

  function adoptarVistaObjetivo(v) {
    vista = v;
    frecuenciaVista = v.frecuencia_muestreo;
    dibujar();
  }

  $("peq-objetivo").addEventListener("change", async (e) => {
    const valor = e.target.value;
    try {
      if (valor === IMPORTAR_OBJETIVO) {
        const r = await invoke("objetivo_importar", {});
        if (r) {
          const [lista, v] = r;
          objetivos = lista;
          adoptarVistaObjetivo(v);
          const c = lista.curvas.find((x) => x.id === lista.elegida);
          if (c) avisar(`Curva objetivo importada: ${c.nombre}`);
        }
      } else {
        adoptarVistaObjetivo(await invoke("objetivo_elegir", { id: valor || null }));
        objetivos.elegida = valor || null;
      }
    } catch (err) {
      avisar(String(err));
    }
    pintarObjetivo();
  });
  // Crear una curva objetivo con la medida + la EQ: se previsualiza en la
  // gráfica mientras se ajusta y se guarda entre las importadas.
  // `pedido` numera las vistas previas: si llegan desordenadas, solo cuenta la última.
  const crear = { abierto: false, temporizador: null, pedido: 0 };
  const corteCrear = $("peq-crear-corte");   // kHz; el valor de partida y los límites están en index.html
  const opcionesCrear = () => ({
    suavizado: Number($("peq-crear-suavizado").value),
    corte_hz: limitar(Number(corteCrear.value) || Number(corteCrear.defaultValue), Number(corteCrear.min), Number(corteCrear.max)) * HZ_POR_KHZ,
    nivel: document.querySelector('input[name="peq-crear-nivel"]:checked').value,
  });
  async function previsualizarCrear() {
    if (!crear.abierto) return;
    const pedido = ++crear.pedido;
    try {
      const r = await invoke("objetivo_desde_eq", { config, opciones: opcionesCrear(), nombre: null });
      if (!crear.abierto || pedido !== crear.pedido) return;
      adoptarVistaObjetivo(r.vista);
      const o = opcionesCrear();
      const n = r.nivel_agudos_db;
      $("peq-crear-resumen").innerHTML =
        `Vista previa en verde. Desde ${(o.corte_hz / HZ_POR_KHZ).toLocaleString("es")} kHz, recta a <b>${n > 0 ? "+" : ""}${n.toFixed(1)} dB</b> sobre 1 kHz` +
        ` (${o.nivel === "picos" ? "media de los picos" : "energía media"} de tus agudos con la EQ).`;
    } catch (e) {
      if (pedido === crear.pedido) $("peq-crear-resumen").textContent = String(e);
    }
  }
  const previsualizarPronto = () => {
    clearTimeout(crear.temporizador);
    crear.temporizador = setTimeout(previsualizarCrear, PREVISUALIZAR_CREACION_MS);
  };
  function pintarCrear() {
    const hay = !!(config && config.medida);
    $("peq-objetivo-crear").disabled = !hay;
    $("peq-objetivo-crear").title = hay
      ? "Crea tu curva objetivo: tus auriculares con tu EQ, suavizados y con los agudos en recta."
      : "Primero carga la medida de tus auriculares (en Auriculares).";
    if (!hay && crear.abierto) cerrarCrear();
  }
  async function cerrarCrear(guardada) {
    crear.abierto = false;
    crear.pedido++;
    clearTimeout(crear.temporizador);
    $("peq-crear-objetivo").hidden = true;
    if (!guardada) {
      // Quita la vista previa: vuelve a la curva elegida.
      try {
        adoptarVistaObjetivo(await invoke("objetivo_elegir", { id: objetivos.elegida }));
      } catch (e) {
        avisar(String(e));
      }
    }
  }
  $("peq-objetivo-crear").addEventListener("click", () => {
    if (!config || !config.medida) return;
    if (crear.abierto) return cerrarCrear();
    // Las dos herramientas usan la línea verde: una a la vez.
    if (edicion.abierto) cerrarEditar(true);
    crear.abierto = true;
    const base = sinExtension(config.medida.nombre || "Mis auriculares").replace(/ \(AutoEQ\)$/, "");
    $("peq-crear-medida").textContent = base;
    if (!$("peq-crear-nombre").value) $("peq-crear-nombre").value = `${base} (mi objetivo)`;
    $("peq-crear-resumen").textContent = "Calculando…";
    $("peq-crear-objetivo").hidden = false;
    previsualizarCrear();
  });
  $("peq-crear-cerrar").addEventListener("click", () => cerrarCrear());
  ["peq-crear-suavizado", "peq-crear-corte"].forEach((id) => $(id).addEventListener("input", previsualizarPronto));
  document.querySelectorAll('input[name="peq-crear-nivel"]').forEach((r) => r.addEventListener("change", previsualizarPronto));
  // La validación y la actualización de la lista son iguales para crear y editar.
  function guardarObjetivo(formulario, campoNombre, guardar, cerrarPanel) {
    formulario.addEventListener("submit", async (e) => {
      e.preventDefault();
      const nombre = campoNombre.value.trim();
      if (!nombre) return avisar("Escribe un nombre para la curva");
      const existia = objetivos.curvas.some(c => !c.integrada && c.nombre.toLowerCase() === nombre.toLowerCase());
      try {
        const r = await guardar(nombre);
        objetivos = r.lista;
        adoptarVistaObjetivo(r.vista);
        await cerrarPanel(true);
        pintarObjetivo();
        avisar("Curva objetivo " + (existia ? "sustituida" : "guardada") + " · " + nombre);
      } catch (err) {
        avisar(String(err));
      }
    });
  }
  guardarObjetivo($("peq-crear-form"), $("peq-crear-nombre"),
    nombre => invoke("objetivo_desde_eq", { config, opciones: opcionesCrear(), nombre }), cerrarCrear);

  // ---------- Ecualizar una curva ----------
  // Una curva base (una curva objetivo o la medida cargada) con filtros
  // propios que solo cambian esa curva, no el sonido. Se previsualiza en
  // verde; la medida con tu EQ (naranja) queda de referencia. Se guarda
  // como curva objetivo o se exporta (CSV / TXT).
  const edicion = { abierto: false, bandas: [], temporizador: null, id: 1, pedido: 0 };
  const MEDIDA_BASE = "medida";
  const TIPOS_EDITAR = [["PK", "Campana"], ["LSQ", "Shelf de graves"], ["HSQ", "Shelf de agudos"]];

  function pintarBasesEditar() {
    const sel = $("peq-editar-base");
    const antes = sel.value;
    sel.replaceChildren();
    if (config && config.medida) sel.append(opcion(MEDIDA_BASE, `Medida: ${sinExtension(config.medida.nombre || "auriculares")}`));
    gruposCurvas(sel, "Curvas incluidas", "Curvas importadas");
    const valores = [...sel.options].map((o) => o.value);
    sel.value = valores.includes(antes) ? antes : valores.includes(objetivos.elegida) ? objetivos.elegida : valores[0] || "";
  }
  function nombreBaseEditar() {
    const sel = $("peq-editar-base");
    const o = sel.options[sel.selectedIndex];
    return o ? o.textContent.replace(/^Medida: /, "").replace(/ \(AutoEQ\)$/, "") : "Curva";
  }

  function campoObjetivo(campo, valor) {
    const { min, max, paso, decimales } = CAMPOS_OBJETIVO[campo];
    const clase = campo === "frecuencia" ? ' class="frecuencia"' : "";
    return `<input${clase} type="number" data-campo="${campo}" min="${min}" max="${max}" step="${paso}" value="${valor.toFixed(decimales)}">`;
  }

  function filaBanda(b, i) {
    const fila = document.createElement("div");
    fila.className = "peq-editar-banda" + (b.activa ? "" : " apagada");
    fila.dataset.id = b.id;
    const opciones = TIPOS_EDITAR.map(([v, t]) => `<option value="${v}"${v === b.tipo ? " selected" : ""}>${t}</option>`).join("");
    fila.innerHTML =
      `<span class="numero">${i + 1}</span>` +
      `<input type="checkbox" data-campo="activa" title="Activar o desactivar este filtro"${b.activa ? " checked" : ""}>` +
      `<select data-campo="tipo">${opciones}</select>` +
      `<label>${campoObjetivo("frecuencia", b.frecuencia)} Hz</label>` +
      `<label>${campoObjetivo("ganancia_db", b.ganancia_db)} dB</label>` +
      `<label>Q ${campoObjetivo("q", b.q)}</label>` +
      `<button type="button" data-quitar title="Quitar este filtro">✕</button>`;
    return fila;
  }
  function pintarBandasEditar() {
    $("peq-editar-bandas").replaceChildren(...edicion.bandas.map(filaBanda));
  }
  const edicionActual = () => ({ base: $("peq-editar-base").value, bandas: edicion.bandas.map((b) => ({ ...b })) });

  async function previsualizarEditar() {
    if (!edicion.abierto) return;
    const resumen = $("peq-editar-resumen");
    if (!$("peq-editar-base").value) return (resumen.textContent = "No hay ninguna curva para ecualizar.");
    const pedido = ++edicion.pedido;
    try {
      const r = await invoke("objetivo_editar", { edicion: edicionActual(), nombre: null });
      if (!edicion.abierto || pedido !== edicion.pedido) return;
      adoptarVistaObjetivo(r.vista);
      const n = edicion.bandas.filter((b) => b.activa && b.ganancia_db !== 0).length;
      resumen.innerHTML =
        `Vista previa en verde, con <b>${n} ${n === 1 ? "filtro" : "filtros"}</b> (0 dB a 1 kHz). ` +
        (config && config.medida
          ? "De referencia, tu medida con tu EQ actual en naranja."
          : "Carga la medida de tus auriculares («Respuesta de auriculares…») para ver tu EQ de referencia.") +
        " Estos filtros no cambian el sonido.";
    } catch (e) {
      if (pedido === edicion.pedido) resumen.textContent = String(e);
    }
  }
  const editarPronto = () => {
    clearTimeout(edicion.temporizador);
    edicion.temporizador = setTimeout(previsualizarEditar, PREVISUALIZAR_EDICION_MS);
  };
  async function cerrarEditar(sinRestaurar) {
    edicion.abierto = false;
    edicion.pedido++;
    clearTimeout(edicion.temporizador);
    $("peq-editar-curva").hidden = true;
    if (!sinRestaurar) {
      try {
        adoptarVistaObjetivo(await invoke("objetivo_elegir", { id: objetivos.elegida }));
      } catch (e) {
        avisar(String(e));
      }
    }
  }
  function nuevaBandaEditar(campos) {
    return { id: edicion.id++, ...PREDETERMINADO, activa: true, ...campos };
  }

  $("peq-objetivo-editar").addEventListener("click", () => {
    if (edicion.abierto) return cerrarEditar();
    if (crear.abierto) cerrarCrear(true);
    edicion.abierto = true;
    pintarBasesEditar();
    pintarBandasEditar();
    if (!$("peq-editar-nombre").value) $("peq-editar-nombre").value = `${nombreBaseEditar()} (editada)`;
    $("peq-editar-resumen").textContent = "Calculando…";
    $("peq-editar-curva").hidden = false;
    previsualizarEditar();
  });
  $("peq-editar-cerrar").addEventListener("click", () => cerrarEditar());
  $("peq-editar-base").addEventListener("change", () => {
    $("peq-editar-nombre").value = `${nombreBaseEditar()} (editada)`;
    previsualizarEditar();
  });
  $("peq-editar-anadir").addEventListener("click", () => {
    edicion.bandas.push(nuevaBandaEditar());
    pintarBandasEditar();
    const filas = $("peq-editar-bandas").children;
    filas[filas.length - 1].querySelector('[data-campo="ganancia_db"]').focus();
    editarPronto();
  });
  $("peq-editar-copiar").addEventListener("click", () => {
    const activas = (config ? config.bandas : []).filter((b) => b.activa);
    if (!activas.length) return avisar("Tu EQ no tiene filtros activos que copiar");
    edicion.bandas = activas.map((b) => nuevaBandaEditar({ tipo: b.tipo, frecuencia: b.frecuencia, ganancia_db: b.ganancia_db, q: b.q }));
    pintarBandasEditar();
    editarPronto();
    avisar(`Copiados ${activas.length} filtros de tu EQ (sin el preamp)`);
  });
  $("peq-editar-vaciar").addEventListener("click", () => {
    edicion.bandas = [];
    pintarBandasEditar();
    editarPronto();
  });
  $("peq-editar-bandas").addEventListener("input", (e) => {
    const fila = e.target.closest(".peq-editar-banda");
    const campo = e.target.dataset.campo;
    const b = fila && edicion.bandas.find((x) => String(x.id) === fila.dataset.id);
    if (!b || !campo) return;
    if (campo === "activa") {
      b.activa = e.target.checked;
      fila.classList.toggle("apagada", !b.activa);
    } else if (campo === "tipo") {
      b.tipo = e.target.value;
    } else {
      const v = Number(e.target.value);
      if (e.target.value === "" || !isFinite(v)) return;
      const { min, max } = CAMPOS_OBJETIVO[campo];
      b[campo] = limitar(v, min, max);
    }
    editarPronto();
  });
  $("peq-editar-bandas").addEventListener("click", (e) => {
    const quitar = e.target.closest("[data-quitar]");
    if (!quitar) return;
    const id = quitar.closest(".peq-editar-banda").dataset.id;
    edicion.bandas = edicion.bandas.filter((b) => String(b.id) !== id);
    pintarBandasEditar();
    editarPronto();
  });
  guardarObjetivo($("peq-editar-form"), $("peq-editar-nombre"),
    nombre => invoke("objetivo_editar", { edicion: edicionActual(), nombre }), cerrarEditar);
  $("peq-editar-exportar").addEventListener("click", async () => {
    const nombre = $("peq-editar-nombre").value.trim() || nombreBaseEditar();
    try {
      const ruta = await invoke("objetivo_exportar", { edicion: edicionActual(), nombre });
      if (ruta) avisar(`Curva exportada: ${ruta}`);
    } catch (err) {
      avisar(String(err));
    }
  });

  $("peq-objetivo-borrar").addEventListener("click", async () => {
    const id = objetivos.elegida;
    if (!id) return;
    try {
      const [lista, v] = await invoke("objetivo_borrar", { id });
      objetivos = lista;
      adoptarVistaObjetivo(v);
    } catch (err) {
      avisar(String(err));
    }
    pintarObjetivo();
  });

  function pintarPreamp() {
    if (!config || !vista) return;
    const v = desplazamiento();
    $("peq-activado").checked = config.activado;
    if (window.bandejaInformar) window.bandejaInformar();
    $("peq-preamp-auto").checked = config.preamp_auto;
    // Con «Auto» el deslizador queda bloqueado: tocarlo por error pasaba a
    // manual y podía subir el volumen de golpe. Para moverlo hay que quitar
    // «Auto» primero (y eso parte del valor que estaba aplicando).
    preamp.disabled = config.preamp_auto;
    preamp.title = config.preamp_auto
      ? "Preamp automático: quita «Auto» para moverlo a mano"
      : "Preamp manual";
    $("peq-preamp-contenedor").title = config.preamp_auto ? TITULO_PREAMP.auto : TITULO_PREAMP.mano;
    $("peq-preamp-contenedor").classList.toggle("bloqueado", config.preamp_auto);
    if (document.activeElement !== preamp || config.preamp_auto) preamp.value = v;
    pintarReglaPreamp(Number(preamp.value));
    $("peq-preamp-valor").textContent = `${v > 0 ? "+" : ""}${v.toFixed(1)}`; // la cifra del cabezal (lleva «dB» al lado)
    // Con «Auto», de dónde sale el valor.
    const estado = $("peq-preamp-estado");
    const a = vista.preamp_auto;
    if (!config.preamp_auto || !config.activado) {
      estado.textContent = "";
      estado.title = "";
    } else if (a && a.analizando) {
      estado.textContent = "midiendo…";
      estado.title = "Midiendo el pico de la pista con esta EQ. Mientras, sigue el preamp anterior.";
    } else if (a && a.album && typeof a.pico_db === "number") {
      estado.textContent = "álbum";
      estado.title = `Pico del álbum con la EQ: ${a.pico_db > 0 ? "+" : ""}${a.pico_db.toFixed(1)} dBTP. Todo el álbum va con este preamp.`;
    } else if (a && typeof a.pico_db === "number") {
      estado.textContent = "pico real";
      estado.title = `Pico con la EQ: ${a.pico_db > 0 ? "+" : ""}${a.pico_db.toFixed(1)} dBTP. El preamp lo deja en −1 dBTP.`;
    } else {
      estado.textContent = "estimado";
      estado.title = "Estimación prudente. El pico real se mide al reproducir cada pista.";
    }
    $("peq").classList.toggle("apagado", !config.activado);
    $("peq-sello").hidden = !!config.activado;
    pintarAB();
    pintarCabecera();
  }

  // Escala del preamp, como un fader de terminal: una marca cada PASO_REGLA_PREAMP_DB, del máximo (arriba) al mínimo
  // (abajo), con su cifra cada ROTULO_REGLA_PREAMP_DB; la línea se rellena de 0 dB al valor y el cabezal (con la cifra)
  // va a la altura exacta del valor. Las alturas van como fracción (0 arriba, 1 abajo) en variables del contenedor.
  let reglaHecha = false;
  // La regla y el control deben tener el mismo recorrido, incluso si la escala
  // de la gráfica de bandas cambia.
  const preamp = $("peq-preamp");
  const preampMin = Number(preamp.min), preampMax = Number(preamp.max);
  const alturaPreamp = db => (preampMax - limitar(db, preampMin, preampMax)) / (preampMax - preampMin);
  function pintarReglaPreamp(v) {
    if (!reglaHecha) {
      const regla = $("peq-preamp-regla");
      for (let db = preampMax; db >= preampMin; db -= PASO_REGLA_PREAMP_DB) {
        const fila = document.createElement("span");
        fila.className = "fr" + (db === 0 ? " cero" : "");
        const cifra = document.createElement("span");
        cifra.className = "n";
        if (db % ROTULO_REGLA_PREAMP_DB === 0) cifra.textContent = db > 0 ? `+${db}` : db < 0 ? `−${-db}` : "0";
        const guia = document.createElement("span");
        guia.className = "g";
        fila.append(cifra, guia);
        regla.append(fila);
      }
      reglaHecha = true;
    }
    const pos = alturaPreamp(v), cero = alturaPreamp(0);
    const contenedor = $("peq-preamp-contenedor").style;
    contenedor.setProperty("--pos", String(pos));
    contenedor.setProperty("--desde", String(Math.min(pos, cero)));
    contenedor.setProperty("--alto", String(Math.abs(pos - cero)));
  }

  // Un control = deslizador + casilla numérica que editan el mismo campo.
  // `limites(b)` da [mín, máx] de lo que se puede escribir; el deslizador
  // abarca su propio rango. `ajustar` redondea.
  function enlazar(idDeslizador, idNumero, campo, leerDeslizador, limites, ajustar) {
    $(idDeslizador).addEventListener("input", (e) => {
      const b = banda();
      if (!b) return;
      const [min, max] = limites(b);
      b[campo] = ajustar(limitar(leerDeslizador(Number(e.target.value)), min, max));
      pintarControles();
      cambiar();
    });
    $(idNumero).addEventListener("input", (e) => {
      const b = banda();
      const v = Number(e.target.value);
      if (!b || e.target.value === "" || !isFinite(v)) return;
      const [min, max] = limites(b);
      b[campo] = ajustar(limitar(v, min, max));
      pintarControles();
      cambiar();
    });
    $(idNumero).addEventListener("blur", pintarControles);
  }
  enlazar("peq-f", "peq-f-num", "frecuencia", (p) => deLog(p, F_MIN, F_MAX), () => [F_MIN_NUM, F_MAX_NUM], redondearF);
  enlazar("peq-g", "peq-g-num", "ganancia_db", (v) => (Math.abs(v) < IMAN_CERO_DB ? 0 : v), () => [-G_LIMITE, G_LIMITE], (v) => redondear(v, 1));

  // Valor inicial de un parámetro: doble clic en su rótulo o su barra; la muesca de Ganancia, con un clic.
  function restaurar(campo) {
    const b = banda();
    if (!b || b[campo] === PREDETERMINADO[campo]) return;
    b[campo] = PREDETERMINADO[campo];
    b.q = limitar(b.q, Q_MIN, qMax(b));
    pintarControles();
    cambiar();
  }
  editor.addEventListener("dblclick", (e) => {
    const fila = e.target.closest(".param[data-campo]");
    if (fila && e.target.closest(".lbl, input.segbar")) restaurar(fila.dataset.campo);
  });
  $("peq-g-cero").addEventListener("click", () => restaurar("ganancia_db"));
  enlazar("peq-q", "peq-q-num", "q", (p) => deLog(p, Q_MIN, Q_MAX), (b) => [Q_MIN, qMax(b)], (v) => redondear(v, 2));

  // Botones − y + que se pueden mantener pulsados: un paso al pulsar; mantenido, tras 0,38 s repite unas
  // 22 veces por segundo y acelera (×5 pasado 1,2 s, ×10 pasados 2,5 s). Con el teclado (Intro/Espacio),
  // un paso por pulsación. `accion(boton, veces)`.
  function autoRepetir(raiz, selector, accion) {
    let espera = null, repite = null, porPuntero = false;
    const parar = () => { clearTimeout(espera); clearInterval(repite); espera = repite = null; };
    raiz.addEventListener("pointerdown", (e) => {
      const k = e.target.closest(selector);
      if (!k || e.button !== 0 || k.disabled) return;
      porPuntero = true;
      parar();
      accion(k, 1);
      const t0 = performance.now();
      espera = setTimeout(() => {
        repite = setInterval(() => {
          if (k.disabled) return parar();
          const s = (performance.now() - t0) / MS_POR_SEGUNDO;
          accion(k, s > REPETICION_RAPIDA.desde_s ? REPETICION_RAPIDA.pasos : s > REPETICION_MEDIA.desde_s ? REPETICION_MEDIA.pasos : 1);
        }, REPETICION_MS);
      }, PULSACION_LARGA_MS);
      try { k.setPointerCapture(e.pointerId); } catch (_) { /* sin captura */ }
    });
    for (const ev of ["pointerup", "pointercancel", "lostpointercapture"]) raiz.addEventListener(ev, parar);
    window.addEventListener("blur", parar);
    raiz.addEventListener("click", (e) => {
      const k = e.target.closest(selector);
      if (!k) return;
      if (porPuntero) { porPuntero = false; return; } // ya se aplicó en pointerdown
      if (!k.disabled) accion(k, 1);
    });
  }

  // Frecuencia: 10 Hz por paso (1 Hz por debajo de 100 Hz, donde 10 Hz es casi media octava);
  // ganancia: 0,1 dB; Q: un 10 %.
  autoRepetir(editor, "[data-paso]", (k, veces) => {
    const b = banda();
    if (!b) return;
    const [campo, d] = k.dataset.paso.split(":");
    const n = Number(d) * veces;
    if (campo === "f") {
      const paso = b.frecuencia + (n > 0 ? 0 : -CASI_NADA_HZ) < F_GRAVES_FINOS_HZ ? PASO_F_GRAVES_HZ : PASO_F_HZ;
      // Primero al múltiplo de `paso` más cercano en esa dirección (105 → 110 o 100), luego los pasos.
      const base = n > 0 ? Math.floor(b.frecuencia / paso + EPSILON) * paso : Math.ceil(b.frecuencia / paso - EPSILON) * paso;
      b.frecuencia = redondearF(limitar(base + n * paso, F_MIN_NUM, F_MAX_NUM));
    } else if (campo === "g") b.ganancia_db = redondear(limitar(b.ganancia_db + n * PASO_GANANCIA_DB, -G_LIMITE, G_LIMITE), 1);
    else b.q = redondear(limitar(b.q * Math.pow(FACTOR_Q_PASO, n), Q_MIN, qMax(b)), 2);
    pintarControles();
    cambiar();
  });

  // Cada menú con banda se pliega pulsando su banda (y se recuerda). Por defecto, todos desplegados.
  (() => {
    const DEF = { bandas: false, comparar: false, grafica: false };
    let pleg = { ...DEF };
    try {
      const guardado = JSON.parse(localStorage.getItem("hifi-peq-menus") || "{}");
      // Bandas y Banda son un solo menú; lo recordado de los dos de antes no vale (sale desplegado)
      if (!guardado.unidas) { delete guardado.bandas; delete guardado.banda; guardado.unidas = true; }
      Object.assign(pleg, guardado);
    } catch {}
    for (const b of document.querySelectorAll("#peq .mb > button.banda[data-menu]")) {
      const panel = b.closest(".mb"), k = b.dataset.menu, nombre = b.textContent.trim().toLowerCase();
      const poner = () => {
        panel.classList.toggle("plegado", !!pleg[k]);
        b.setAttribute("aria-expanded", String(!pleg[k]));
        b.title = (pleg[k] ? "Desplegar " : "Plegar ") + nombre;
      };
      poner();
      b.addEventListener("click", () => {
        pleg[k] = !pleg[k];
        poner();
        try { localStorage.setItem("hifi-peq-menus", JSON.stringify(pleg)); } catch {}
        rotulos();
      });
    }
  })();

  // El rótulo de cada banda se queda en la parte de abajo que se ve del botón al desplazar,
  // sin salirse del botón (arriba queda sitio para la flecha).
  const rotulos = (() => {
    let pend = 0;
    const recorte = (el) => {
      let abajo = innerHeight;
      for (let p = el.parentElement; p; p = p.parentElement) {
        const o = getComputedStyle(p).overflowY;
        if (o !== "visible") abajo = Math.min(abajo, p.getBoundingClientRect().bottom);
      }
      return abajo;
    };
    const medir = () => {
      pend = 0;
      for (const b of document.querySelectorAll("#peq .mb > button.banda > .bt")) {
        const boton = b.parentElement, r = boton.getBoundingClientRect();
        if (!r.height) continue;
        const largo = b.getBoundingClientRect().height;
        const libre = r.height - RELLENO_BANDA_PX - FLECHA_BANDA_PX - largo;
        const oculto = r.bottom - recorte(boton);
        const sube = Math.max(0, Math.min(oculto, libre));
        b.style.setProperty("--sube", Math.round(sube) + "px");
      }
    };
    // (cualquier desplazamiento de la ventana llega aquí, también el de la biblioteca: con el PEQ cerrado no se mide)
    const pedir = () => { if (!pend && abierto) pend = requestAnimationFrame(medir); };
    document.addEventListener("scroll", pedir, true);
    addEventListener("resize", pedir);
    const ro = new ResizeObserver(pedir);
    ro.observe($("peq"));
    for (const m of document.querySelectorAll("#peq .mb")) ro.observe(m);
    return pedir;
  })();

  $("peq-tipos").addEventListener("click", (e) => {
    const b = banda();
    const boton = e.target.closest("button[data-tipo]");
    if (!b || !boton) return;
    b.tipo = boton.dataset.tipo;
    if (esShelf(b) && b.q > Q_MAX_SHELF) b.q = Q_MAX_SHELF;
    pintarControles();
    cambiar();
  });

  // ---------- Comparación A/B con el volumen igualado ----------

  // A es tu EQ; B, la pista sin EQ u otro perfil (un preset, uno importado
  // o uno de AutoEQ). El motor mide la sonoridad (EBU R128) de la pista con
  // cada uno y baja el lado más fuerte, para que ninguno gane solo por
  // sonar más alto. Los dos suenan a la vez y se cambia con un fundido.
  let ab = null;      // estado.comparacion del motor (null: sin comparación)
  let abHasta = 0;    // hasta cuándo manda lo pedido sobre lo que dice el motor
  let perfilB = null; // { nombre, config, vista } (null: B es sin EQ)
  const TITULO_AB = $("peq-ab-sw").title;
  const conSigno = (v) => `${v > 0 ? "+" : v < 0 ? "−" : ""}${Math.abs(v).toFixed(1)}`;
  const nombreA = () => nombreEq || "EQ actual";
  const nombreB = () => (perfilB ? perfilB.nombre : "Sin EQ");

  // ¿Hay EQ que comparar? (lo mismo que `Config::plana` en el motor)
  function hayEq(c) {
    if (!c || !c.activado) return false;
    return c.bandas.some((b) => b.activa && b.ganancia_db !== 0) ||
      !!(c.grafica && c.grafica.activa && c.grafica.puntos.some((p) => p[1] !== 0)) ||
      (!c.preamp_auto && c.preamp_db !== 0);
  }

  async function pedirAB(lado) {
    ab = lado ? { ...(ab || {}), lado } : null;
    abHasta = Date.now() + AB_MANDA_PEDIDO_MS;
    // Sin foco en el botón, para que la tecla C siga funcionando.
    const foco = document.activeElement;
    if (foco && foco.closest && foco.closest("#peq-ab, #peq-deck") && foco.tagName !== "SELECT" && foco.id !== "peq-ab-sw") {
      document.activeElement.blur();
    }
    pintarAB();
    dibujar();
    try {
      await invoke("peq_comparar", { lado });
    } catch (e) {
      avisar(String(e));
    }
  }

  // Fija el perfil B (null: sin EQ). Si la comparación está en marcha, el
  // cambio suena al momento (sin clics) y el volumen se vuelve a igualar.
  async function fijarB(config, nombre, extra) {
    try {
      const v = await invoke("peq_perfil_b", { config: config || null });
      perfilB = config ? { nombre: nombre || "Perfil B", config: v.config, vista: v, ...(extra || {}) } : null;
      if (ab) abHasta = 0;
      pintarSelectorB();
      pintarAB();
      dibujar();
      return true;
    } catch (e) {
      avisar(String(e));
      pintarSelectorB();
      return false;
    }
  }

  // Perfil de AutoEQ (o importado) elegido para B.
  window.peqPerfilBImportado = async (r) => {
    const nombre = r.nombre.replace(/\.(txt|json|cfg|conf)$/i, "");
    if (!(await fijarB(r.vista.config, nombre))) return false;
    avisar(`B: ${nombre}`);
    return true;
  };

  let presetsB = [];
  async function pintarSelectorB(recargar) {
    const sel = $("peq-ab-perfil-b");
    if (recargar || !pintarSelectorB.cargado) {
      try {
        presetsB = await invoke("peq_presets");
        pintarSelectorB.cargado = true;
      } catch (e) {
        presetsB = [];
      }
    }
    const preset = perfilB && !perfilB.guardado ? presetsB.findIndex((p) => p.nombre === perfilB.nombre && JSON.stringify(p.config.bandas) === JSON.stringify(perfilB.config.bandas)) : -1;
    const guardado = indiceGuardado();
    let html = `<option value="">Sin EQ</option>`;
    if (guardado >= 0 || (perfilB && perfilB.guardado)) html += `<option value="guardado">Versión guardada</option>`;
    if (perfilB && !perfilB.guardado && preset < 0) html += `<option value="actual">${esc(perfilB.nombre)}</option>`;
    if (presetsB.length) {
      html += `<optgroup label="Presets">${presetsB.map((p, i) => `<option value="preset:${i}">${esc(p.nombre)}</option>`).join("")}</optgroup>`;
    }
    html += `<optgroup label="Otro perfil"><option value="importar">Importar archivo…</option><option value="autoeq">Buscar en AutoEQ…</option></optgroup>`;
    sel.innerHTML = html;
    sel.value = !perfilB ? "" : perfilB.guardado ? "guardado" : preset >= 0 ? `preset:${preset}` : "actual";
  }
  // El preset con el nombre del perfil, si el perfil tiene cambios sin guardar (para comparar con lo guardado).
  function indiceGuardado() {
    if (!config || !nombreEq || firma(config) === firmaGuardada) return -1;
    return presetsB.findIndex((p) => p.nombre === nombreEq);
  }
  // B elegido a mano: entonces pulsar B no lo cambia.
  let bAMano = false;
  async function bGuardadaSiToca() {
    if (bAMano || perfilB) return;
    const i = indiceGuardado();
    if (i >= 0) await fijarB(presetsB[i].config, "Versión guardada", { guardado: true });
  }

  $("peq-ab-perfil-b").addEventListener("change", async (e) => {
    const v = e.target.value;
    e.target.blur();
    bAMano = true;
    if (v === "") return fijarB(null);
    if (v === "actual") return;
    if (v === "guardado") {
      const i = indiceGuardado();
      if (i >= 0) await fijarB(presetsB[i].config, "Versión guardada", { guardado: true });
      else pintarSelectorB();
      return;
    }
    if (v.startsWith(PREFIJO_PRESET)) {
      const p = presetsB[Number(v.slice(PREFIJO_PRESET.length))];
      if (p) await fijarB(p.config, p.nombre);
      return;
    }
    // Importar y AutoEQ: el selector vuelve a lo que había hasta tener el perfil.
    pintarSelectorB();
    if (v === "importar") {
      try {
        const r = await invoke("peq_importar", {});
        if (r) await window.peqPerfilBImportado(r);
      } catch (err) {
        avisar(String(err));
      }
    } else if (v === "autoeq" && window.autoeqParaB) {
      // Después del clic que eligió la opción (si no, lo cerraría).
      setTimeout(window.autoeqParaB, ABRIR_AUTOEQ_MS);
    }
  });

  async function intercambiar() {
    try {
      const [va, vb] = await invoke("peq_intercambiar");
      const nombre = nombreA();
      nombreEq = perfilB.nombre;
      perfilB = { nombre, config: vb.config, vista: vb };
      // Sigue sonando lo mismo, que ahora es el otro lado.
      if (ab) {
        ab = { ...ab, lado: ab.lado === "a" ? "b" : "a" };
        abHasta = Date.now() + AB_MANDA_INTERCAMBIO_MS;
      }
      adoptar(va);
      config = structuredClone(va.config);
      fijarNombre(nombreEq);
      elegida = config.bandas.length ? config.bandas[0].id : null;
      repintar();
      pintarSelectorB();
      avisar(`Tu EQ es ahora «${nombreEq}»; B es «${nombre}»`);
    } catch (e) {
      avisar(String(e));
    }
  }

  function pintarAB() {
    const posible = !config || hayEq(config);
    const sistema = document.body.classList.contains("modo-sistema");
    const activa = !!ab, enB = activa && ab.lado === "b";
    const sw = $("peq-ab-sw");
    sw.setAttribute("aria-checked", String(enB));
    sw.disabled = sistema || (!posible && !activa);
    sw.title = sistema ? "En modo Windows no se puede comparar" : posible || activa ? TITULO_AB : "Activa la EQ para poder compararla";
    const deck = $("peq-deck");
    deck.dataset.ab = enB ? "b" : "a";
    deck.classList.toggle("eqoff2", sw.disabled);
    // mandos A / B y la LCD que dice qué suena
    for (const [id, on] of [["peq-ab-a", !enB], ["peq-ab-b", enB]]) {
      const m = $(id);
      m.setAttribute("aria-pressed", String(on));
      m.disabled = sw.disabled;
      m.title = sw.disabled ? sw.title : id === "peq-ab-a" ? "Escuchar tu EQ (C)" : "Escuchar B al mismo volumen percibido (C)";
    }
    deck.classList.toggle("comparando", activa);
    $("peq").classList.toggle("comparando-b", enB);
    $("peq-ab-b-nombre").textContent = `B · ${nombreB()}`;
    $("peq-ab-intercambiar").hidden = !(enB && perfilB);
    $("peq-grafica-marco").classList.toggle("oyendo-b", enB);
    const sello = $("peq-sello-b");
    sello.hidden = !activa;
    sello.textContent = enB ? `Suena B · ${nombreB()}` : "Suena A · Tu EQ";
    mezclaAB(enB ? 1 : 0);
    const t = $("peq-ab-texto");
    if (!activa) {
      // Lista para comparar, sin texto; si no se puede, por qué.
      t.textContent = posible && !sistema ? "" : sistema ? "No disponible en modo Windows" : "Enciende la EQ para comparar";
      t.title = "";
      return;
    }
    if (typeof ab.b_db !== "number") {
      t.textContent = "Igualando el volumen…";
      t.title = "";
      return;
    }
    // Cuánto se toca cada lado para igualarlos (nunca se sube un perfil: se baja el más fuerte).
    const g = (db) => (Math.abs(db) < UMBRAL_SIGNO_DB ? "tal cual" : db < 0 ? `baja ${Math.abs(db).toFixed(1)} dB` : `sube ${db.toFixed(1)} dB`);
    let base;
    if (ab.base === "medida" && typeof ab.lufs === "number") base = `Igualados a <b>${conSigno(ab.lufs)} LUFS</b>`;
    else if (ab.base === "medida") base = "Igualados";
    else if (ab.midiendo) base = "Igualado provisional, midiendo";
    else if (ab.base === "otra_pista") base = "Igualado con la pista anterior";
    else base = "Igualado con la curva";
    t.innerHTML = `${base}: A <b>${g(ab.a_db)}</b>, B <b>${g(ab.b_db)}</b>`;
    const d = ab.diferencia_db;
    const que = ab.base === "medida" ? "esta pista" : "la música (estimación)";
    const medida = "(EBU R128, en toda la pista). ";
    if (ab.perfil_b) {
      t.title =
        `Con su preamp, A suena ${Math.abs(d).toFixed(1)} dB ${d >= 0 ? "más" : "menos"} fuerte que B en ${que} ` + medida +
        "Se baja el más fuerte; ninguno sube. " +
        "Los dos suenan a la vez: el cambio es instantáneo, sin clics.";
    } else {
      t.title =
        `Con su preamp, la EQ ${d >= 0 ? "sube" : "baja"} la sonoridad de ${que} ${Math.abs(d).toFixed(1)} dB ` + medida +
        (ab.a_db < 0
          ? "Sin margen para subir la fuente, se baja el lado con EQ. "
          : "El lado sin EQ se ajusta; el lado con EQ no cambia. ") +
        "Mientras dura la comparación, sin EQ no es bit-perfect.";
    }
  }

  $("peq-ab-intercambiar").addEventListener("click", intercambiar);
  pintarSelectorB();

  // Mandos A y B: escuchar ese lado (B empieza la comparación; A la deja en A).
  $("peq-ab-a").addEventListener("click", () => { if (ab && ab.lado === "b") pedirAB("a"); });
  $("peq-ab-b").addEventListener("click", async () => {
    if (ab && ab.lado === "b") return;
    if (config && !hayEq(config) && !ab) return avisar("Activa la EQ para poder compararla");
    await bGuardadaSiToca();
    pedirAB("b");
  });

  // Tecla C (desde cualquier pantalla): empieza la comparación o cambia de lado.
  // C pulsada y soltada alterna A/B; mantenida, se oye el otro lado solo mientras se pulsa y al soltar vuelve a lo de antes.
  let abPulsada = null;
  window.peqAlternarAB = async () => {
    abPulsada = { antes: ab ? ab.lado : null, desde: performance.now() };
    if (!ab) {
      if (config && !hayEq(config)) return avisar("Activa la EQ para poder compararla");
      await bGuardadaSiToca();
      pedirAB("b");
    } else {
      pedirAB(ab.lado === "b" ? "a" : "b");
    }
    avisar(ab && ab.lado === "b" ? `B: ${nombreB()} (volumen igualado)` : `A: ${nombreA()}`);
  };
  window.peqSoltarAB = () => {
    const p = abPulsada;
    abPulsada = null;
    if (!p || performance.now() - p.desde < AB_MANTENER_MS || p.antes === (ab ? ab.lado : null)) return;
    pedirAB(p.antes);
    avisar(p.antes === "b" ? `B: ${nombreB()} (volumen igualado)` : `A: ${nombreA()}`);
  };

  // ---------- Aviso de subida brusca de volumen ----------

  // Quitar o apagar una EQ con mucho preamp negativo sube el volumen de
  // golpe (un perfil con −15 dB de preamp pasa a sonar 15 dB más fuerte).
  // Antes de un cambio así se pide confirmación.

  // ¿Se puede pasar a una configuración con este nivel sin preguntar, o el
  // usuario lo confirmó?
  async function nivelAceptado(nivelNuevo, accion) {
    if (!vista || typeof vista.nivel_db !== "number" || typeof nivelNuevo !== "number") return true;
    const subida = nivelNuevo - vista.nivel_db;
    // El aviso en amarillo y el consejo debajo (app.js).
    return subida < UMBRAL_SUBIDA_DB || preguntarSubida(`${esc(accion)} subirá el volumen unos ${subida.toFixed(1)} dB de golpe.`, "peq");
  }

  async function configAceptada(nueva, accion) {
    let v;
    try {
      v = await invoke("peq_previsualizar", { config: nueva });
    } catch (e) {
      return true;
    }
    return nivelAceptado(v.nivel_db, accion);
  }

  function repintar() {
    if (config && !banda()) elegida = config.bandas.length ? config.bandas[0].id : null;
    pintarControles();
    pintarPreamp();
    pintarGrafica();
    pintarMedida();
    dibujar();
  }

  // Aplica un cambio puntual (interruptor, quitar…) comprobando antes el
  // salto de volumen. Si se cancela, la interfaz vuelve a lo que había.
  async function aplicarSeguro(accion, mutar) {
    const nueva = structuredClone(config);
    mutar(nueva);
    if (!(await configAceptada(nueva, accion))) {
      repintar();
      return false;
    }
    config = nueva;
    repintar();
    cambiar();
    return true;
  }

  // ---------- Preamp, interruptor general, quitar ----------

  preamp.addEventListener("input", (e) => {
    // Segunda barrera por si llega un evento con el deslizador bloqueado.
    if (config.preamp_auto) {
      pintarPreamp();
      return;
    }
    config.preamp_db = redondear(Number(e.target.value), 1);
    pintarPreamp();
    cambiar();
  });
  // El fader con el ratón: se arrastra desde donde se agarra (sin salto, ni al pulsar fuera del cabezal: pulsar no
  // cambia nada, y menos sube el volumen), con Mayús a una décima de la velocidad, como los nodos de la gráfica.
  // El deslizador queda para el teclado y los lectores de pantalla.
  const faderPreamp = $("peq-preamp-contenedor");
  const recorridoPreamp = faderPreamp.querySelector(".pista");
  let arrastrePreamp = null;
  const anclarPreamp = (y, fino) => ({ y, db: Number(preamp.value), fino });
  faderPreamp.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || preamp.disabled) return;
    e.preventDefault();
    preamp.focus({ preventScroll: true });
    faderPreamp.setPointerCapture(e.pointerId);
    faderPreamp.classList.add("arrastrando", "con-raton");
    arrastrePreamp = anclarPreamp(e.clientY, e.shiftKey);
  });
  faderPreamp.addEventListener("pointermove", (e) => {
    if (!arrastrePreamp || preamp.disabled) return;
    if (e.shiftKey !== arrastrePreamp.fino) arrastrePreamp = anclarPreamp(e.clientY, e.shiftKey);
    const alto = recorridoPreamp.getBoundingClientRect().height;
    if (!alto) return;
    const k = arrastrePreamp.fino ? ARRASTRE_FINO : 1;
    const db = arrastrePreamp.db - ((e.clientY - arrastrePreamp.y) / alto) * (preampMax - preampMin) * k;
    const nuevo = redondear(limitar(db, preampMin, preampMax), 1);
    if (nuevo === Number(preamp.value)) return;
    preamp.value = nuevo;
    preamp.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const soltarPreamp = () => {
    arrastrePreamp = null;
    faderPreamp.classList.remove("arrastrando");
  };
  for (const tipo of ["pointerup", "pointercancel", "lostpointercapture"]) faderPreamp.addEventListener(tipo, soltarPreamp);
  preamp.addEventListener("keydown", () => faderPreamp.classList.remove("con-raton"));
  // Doble clic en el preamp (rótulo o barra): vuelve a Automático, lo más seguro.
  document.querySelector("#peq .gfila .pre").addEventListener("dblclick", (e) => {
    if (!config || config.preamp_auto || !e.target.closest(".lbl, #peq-preamp-contenedor")) return;
    aplicarSeguro("Activar el preamp automático", (n) => (n.preamp_auto = true));
  });
  $("peq-preamp-auto").addEventListener("change", (e) => {
    const auto = e.target.checked;
    aplicarSeguro(auto ? "Activar el preamp automático" : "Pasar a preamp manual", (n) => {
      // Al pasar a manual se parte del valor que estaba aplicando el automático.
      if (!auto) n.preamp_db = redondear(vista.preamp_efectivo, 1);
      n.preamp_auto = auto;
    });
  });
  $("peq-activado").addEventListener("change", (e) => {
    const activado = e.target.checked;
    aplicarSeguro(activado ? "Activar el ecualizador" : "Apagar el ecualizador", (n) => (n.activado = activado));
  });

  // ---------- Curva gráfica e importación ----------

  $("peq-grafica-activa").addEventListener("change", (e) => {
    if (!config.grafica) return;
    const activa = e.target.checked;
    aplicarSeguro(activa ? "Activar la curva gráfica" : "Desactivar la curva gráfica", (n) => (n.grafica.activa = activa));
  });
  $("peq-grafica-quitar").addEventListener("click", () => {
    aplicarSeguro("Quitar la curva gráfica", (n) => (n.grafica = null));
  });
  // «Respuesta de auriculares…» abre el buscador de medidas de AutoEQ
  // (autoeq.js), que también ofrece abrir un archivo.
  $("peq-medida-cargar").addEventListener("click", (e) => {
    if (!window.autoeqMedidas) return window.peqCargarMedidaArchivo();
    e.stopPropagation();
    window.autoeqMedidas();
  });
  // La vista que devuelve el motor tras cargar una medida (de un archivo o
  // de AutoEQ): solo cambia la medida, los filtros siguen igual.
  window.peqMedidaCargada = (v) => {
    vista = v;
    frecuenciaVista = v.frecuencia_muestreo;
    config.medida = structuredClone(v.config.medida);
    pintarMedida();
    dibujar();
  };
  window.peqCargarMedidaArchivo = async () => {
    try {
      const v = await invoke("peq_cargar_medida", {});
      if (!v) return;
      window.peqMedidaCargada(v);
      avisar(`Medida cargada: ${config.medida.nombre} (${config.medida.puntos.length} puntos)`);
    } catch (e) {
      avisar(String(e));
    }
  };
  $("peq-medida-visible").addEventListener("change", (e) => {
    if (!config.medida) return;
    config.medida.visible = e.target.checked;
    dibujar();
    enviar(true);
  });
  $("peq-medida-exportar").addEventListener("click", async () => {
    try {
      const ruta = await invoke("medida_exportar", {});
      if (ruta) avisar(`Medida exportada: ${ruta}`);
    } catch (err) {
      avisar(String(err));
    }
  });
  $("peq-medida-quitar").addEventListener("click", () => {
    config.medida = null;
    pintarMedida();
    cambiar();
  });
  $("peq-importado-cerrar").addEventListener("click", () => ($("peq-importado").hidden = true));

  function mostrarImportado(r, notas = []) {
    const partes = [r.formato];
    const c = r.vista.config;
    if (c.bandas.length) partes.push(`${c.bandas.length} ${c.bandas.length === 1 ? "banda" : "bandas"}`);
    if (c.grafica) partes.push(`curva de ${c.grafica.puntos.length} puntos`);
    partes.push(c.preamp_auto ? "preamp auto (pico real de cada pista)" : `preamp ${c.preamp_db > 0 ? "+" : ""}${c.preamp_db.toFixed(1)} dB`);
    $("peq-importado-texto").innerHTML = `<b>${esc(r.nombre)}</b> · ${esc(partes.join(" · "))}`;
    $("peq-importado-avisos").innerHTML =
      notas.map((n) => `<li class="nota">${esc(n)}</li>`).join("") + r.avisos.map((a) => `<li>${esc(a)}</li>`).join("");
    pintarFiltrosImportado(r);
    $("peq-importado").hidden = false;
  }

  // Perfiles de Poweramp: elegir entre la curva analógica del perfil y sonar
  // como en Poweramp (biquads del Cookbook, distintos en agudos).
  function pintarFiltrosImportado(r) {
    const caja = $("peq-importado-filtros");
    caja.hidden = !r.elegir_filtros;
    if (!r.elegir_filtros) return;
    const filtros = (config && config.filtros) || "analogicos";
    for (const radio of caja.querySelectorAll("input[name=peq-filtros]")) radio.checked = radio.value === filtros;
    const d = r.diferencia_cookbook;
    const cuanto =
      d && Math.abs(d[0]) >= DIFERENCIA_VISIBLE_DB
        ? `Con este perfil, en Poweramp hay ${Math.abs(d[0]).toFixed(1)} dB ${d[0] < 0 ? "menos" : "más"} a ${d[1] >= HZ_POR_KHZ ? (d[1] / HZ_POR_KHZ).toFixed(1).replace(".0", "") + " kHz" : Math.round(d[1]) + " Hz"} (reproduciendo a 44.1 kHz). `
        : "Con este perfil la diferencia es inapreciable. ";
    $("peq-importado-nota-filtros").textContent =
      cuanto +
      "Poweramp cambia los agudos a 44.1/48 kHz. " +
      "«Como suena en Poweramp»: si lo afinaste a oído allí. «Curva del perfil»: si viene de una medida (AutoEq). " +
      "A 88.2 kHz o más suenan casi igual.";
  }

  $("peq-importado-filtros").addEventListener("change", async (e) => {
    const radio = e.target.closest("input[name=peq-filtros]");
    if (!radio || !config) return;
    const nueva = structuredClone(config);
    nueva.filtros = radio.value;
    if (!(await configAceptada(nueva, radio.value === "cookbook" ? "Sonar como en Poweramp" : "Usar la curva del perfil"))) {
      for (const r of $("peq-importado-filtros").querySelectorAll("input[name=peq-filtros]")) r.checked = r.value === (config.filtros || "analogicos");
      return;
    }
    config = nueva;
    await enviar(true);
    avisar(radio.value === "cookbook" ? "Las bandas suenan como en Poweramp" : "Las bandas siguen la curva del perfil");
  });

  // Adopta un perfil importado (de un archivo o de AutoEQ): comprueba el
  // salto de volumen, lo aplica y muestra el resumen. `notas` son líneas
  // informativas para el resumen. Devuelve false si se canceló.
  async function adoptarImportado(r, notas = []) {
    if (!(await nivelAceptado(r.vista.nivel_db, `Cargar «${r.nombre}»`))) {
      avisar("Importación cancelada");
      return false;
    }
    await invoke("peq_definir", { config: r.vista.config, guardar: true });
    vista = r.vista;
    frecuenciaVista = r.vista.frecuencia_muestreo;
    config = structuredClone(r.vista.config);
    elegida = config.bandas.length ? config.bandas[0].id : null;
    repintar();
    mostrarImportado(r, notas);
    fijarNombre(r.nombre.replace(/\.(txt|json|cfg|conf)$/i, ""));
    return true;
  }
  window.peqAdoptarImportado = adoptarImportado;

  $("peq-importar").addEventListener("click", async () => {
    $("peq-presets").hidden = true;
    try {
      const r = await invoke("peq_importar", {});
      if (!r) return;
      if (await adoptarImportado(r)) avisar(`Perfil importado: ${r.formato}`);
    } catch (e) {
      avisar(String(e));
    }
  });

  // ---------- Exportar ----------

  // Nombre del perfil o preset cargado, para proponer el nombre del archivo.
  let nombreEq = "";
  const menuExportar = $("peq-exportar-menu");
  function cerrarExportar() {
    menuExportar.hidden = true;
    $("peq-exportar").setAttribute("aria-expanded", "false");
  }
  $("peq-exportar").addEventListener("click", (e) => {
    e.stopPropagation();
    if (!menuExportar.hidden) return cerrarExportar();
    menuExportar.hidden = false;
    $("peq-exportar").setAttribute("aria-expanded", "true");
    menuExportar.querySelector("button").focus();
  });
  $("peq-btn-presets").addEventListener("click", cerrarExportar);
  document.addEventListener("click", cerrarExportar);
  menuExportar.addEventListener("keydown", (e) => {
    const botones = [...menuExportar.querySelectorAll("button")];
    const i = botones.indexOf(document.activeElement);
    if (e.key === "Escape") {
      cerrarExportar();
      $("peq-exportar").focus();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      botones[(i + (e.key === "ArrowDown" ? 1 : botones.length - 1)) % botones.length].focus();
    }
  });
  menuExportar.addEventListener("click", async (e) => {
    e.stopPropagation();
    const boton = e.target.closest("button[data-destino]");
    if (!boton || !config) return;
    cerrarExportar();
    $("peq-presets").hidden = true;
    try {
      const r = await invoke("peq_exportar", { config, destino: boton.dataset.destino, nombre: nombreEq });
      if (!r) return;
      mostrarExportado(r);
      avisar(`EQ exportada: ${r.archivo}`);
    } catch (err) {
      avisar(String(err));
    }
  });

  // El resumen usa la misma caja que la importación.
  function mostrarExportado(r) {
    $("peq-importado-texto").innerHTML = `Exportada para ${esc(r.formato)}: <b>${esc(r.archivo)}</b> · ${esc(r.resumen)}`;
    $("peq-importado-avisos").innerHTML = r.avisos.map((a) => `<li>${esc(a)}</li>`).join("");
    $("peq-importado-filtros").hidden = true;
    $("peq-importado").hidden = false;
  }

  // ---------- Presets ----------

  async function pintarPresets(lista) {
    lista = lista || (await invoke("peq_presets"));
    $("peq-lista-presets").innerHTML = lista.length
      ? lista.map((p, i) => {
        // Sus salidas y la tecla «Vincular», que abre sus casillas a la derecha del menú (escucha.js).
        const v = window.escuchaVinculos ? window.escuchaVinculos(p.nombre) : { enFila: "" };
        return `<li data-i="${i}"${p.nombre === nombreEq ? ' aria-current="true"' : ""}><button class="opt" data-cargar="${i}"><span class="t">${p.nombre === nombreEq ? "►" : ""}</span><span class="nombre">${esc(p.nombre)}</span></button>${v.enFila}<button class="it quiet x" data-borrar="${i}" title="Borrar">✕</button></li>`;
      }).join("")
      : `<li class="vacio">Todavía no hay perfiles guardados.</li>`;
    pintarPresets.lista = lista;
    // El selector del perfil B ofrece los mismos presets.
    presetsB = lista;
    pintarSelectorB.cargado = true;
    pintarSelectorB();
  }
  // escucha.js repinta la lista al saber o cambiar los vínculos de cada perfil con sus salidas.
  window.peqRepintarPresets = () => { if (pintarPresets.lista) pintarPresets(pintarPresets.lista); };
  $("peq-btn-presets").addEventListener("click", async (e) => {
    e.stopPropagation();
    const menu = $("peq-presets");
    menu.hidden = !menu.hidden;
    if (!menu.hidden) await pintarPresets();
  });
  $("peq-presets").addEventListener("click", (e) => e.stopPropagation());
  document.addEventListener("click", () => ($("peq-presets").hidden = true));
  // El botón del perfil dice si su menú está abierto; al cerrarlo se deja de pedir un nombre.
  new MutationObserver(() => {
    const cerrado = $("peq-presets").hidden;
    $("peq-btn-presets").setAttribute("aria-expanded", String(!cerrado));
    if (cerrado) dejarDeNombrar();
  }).observe($("peq-presets"), { attributes: true, attributeFilter: ["hidden"] });
  $("peq-lista-presets").addEventListener("click", async (e) => {
    const borrar = e.target.closest("button[data-borrar]");
    try {
      if (borrar) {
        await pintarPresets(await invoke("peq_borrar_preset", { nombre: pintarPresets.lista[Number(borrar.dataset.borrar)].nombre }));
        return;
      }
      const li = e.target.closest("li[data-i]");
      if (!li) return;
      $("peq-presets").hidden = true;
      await cargarPreset(pintarPresets.lista[Number(li.dataset.i)]);
    } catch (err) {
      avisar(String(err));
    }
  });
  // Carga un preset en la EQ en uso, con el aviso de salto de volumen.
  async function cargarPreset(p) {
    // Un preset sin medida conserva la de los auriculares cargada.
    const medida = config && config.medida;
    const nueva = structuredClone(p.config);
    if (!nueva.medida && medida) nueva.medida = medida;
    if (!(await configAceptada(nueva, `Cargar el preset «${p.nombre}»`))) return false;
    config = nueva;
    fijarNombre(p.nombre);
    elegida = config.bandas.length ? config.bandas[0].id : null;
    repintar();
    await enviar(true);
    avisar(`Preset «${p.nombre}» cargado`);
    return true;
  }
  // Perfiles de escucha (escucha.js): poner un preset a la salida en uso.
  window.peqCargarPreset = async (nombre) => {
    if (!config) adoptar(await invoke("peq_obtener"));
    const p = (await invoke("peq_presets")).find((x) => x.nombre === nombre);
    if (!p) throw new Error("Ese perfil ya no existe.");
    return cargarPreset(p);
  };

  // ---------- Crear un perfil o ponerle nombre ----------
  // La tecla larga «Crear perfil nuevo» se vuelve en su sitio el campo del nombre, tecleando la pista como el título de
  // lo que suena (consola.js `teclear`). Crear: un perfil vacío con su primera banda, guardado ya con ese nombre. Guardar
  // (Guardar sin nombre, Ctrl+Mayús+S): la EQ que suena, con ese nombre. Escape vuelve a la tecla (tecleándola) y
  // cerrar el menú no hace nada (tampoco se añade la banda que pedía el nombre).
  const formNombre = $("peq-form-preset"), campoNombre = $("peq-nombre-preset"), teclaCrear = $("peq-crear");
  let nombrar = null; // { modo: "crear" | "guardar", banda: lo que pidió la primera banda (o nada) }
  function pedirNombre(modo, banda = null, valor = "") {
    nombrar = { modo, banda };
    const menu = $("peq-presets");
    if (menu.hidden) {
      menu.hidden = false;
      pintarPresets();
    }
    teclaCrear.hidden = true;
    formNombre.hidden = false;
    campoNombre.value = valor;
    campoNombre.focus();
    campoNombre.select();
    // La pista se teclea y se queda, tenue, hasta la primera letra (peq-consola.css): así se ve que espera un nombre.
    // Lo que se escriba mientras se teclea ya entra en el campo.
    teclearEn($("peq-nombre-pista"), PISTA_NOMBRE);
  }
  // `animado`: la tecla vuelve tecleándose (Escape); al cerrar el menú vuelve quieta.
  function dejarDeNombrar(animado = false) {
    if (!nombrar) return;
    nombrar = null;
    formNombre.hidden = true;
    teclaCrear.hidden = false;
    campoNombre.value = "";
    if (animado) teclearEn($("peq-crear-t"), TECLA_CREAR);
  }
  // Como el título de lo que suena; sin consola.js (o con movimiento reducido), de golpe.
  // Devuelve cuánto dura la animación (ms).
  const teclearEn = (el, texto) => {
    if (window.teclear) return window.teclear(el, texto) || 0;
    el.textContent = texto;
    return 0;
  };
  teclaCrear.addEventListener("click", () => pedirNombre("crear"));
  campoNombre.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    dejarDeNombrar(true);
    teclaCrear.focus();
  });
  formNombre.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!nombrar) return;
    const { modo, banda } = nombrar, nombre = campoNombre.value.trim();
    if (!nombre) return avisar("Escribe un nombre");
    try {
      const mismo = (p) => p.nombre.toLowerCase() === nombre.toLowerCase();
      if ((await invoke("peq_presets")).some(mismo) && !(modo === "guardar" && nombre === nombreEq)) return avisar(`Ya hay un perfil «${nombre}»`);
      if (modo === "crear" && !(await empezarPerfil(banda))) return;
      await enviar(true);
      const lista = await invoke("peq_guardar_preset", { nombre });
      fijarNombre(nombre);
      await pintarPresets(lista);
      $("peq-presets").hidden = true;
      avisar(modo === "crear" ? `Perfil «${nombre}» creado` : `Perfil «${nombre}» guardado`);
    } catch (err) {
      avisar(String(err));
    }
  });
  // Un perfil vacío (sin curva gráfica, preamp automático) con su primera banda. La medida de los auriculares se queda.
  async function empezarPerfil(banda) {
    const primera = { id: 1, ...PREDETERMINADO, activa: true, ...banda };
    const ok = await aplicarSeguro("Crear un perfil nuevo", (n) => {
      n.bandas = [primera];
      n.grafica = null;
      n.preamp_db = 0;
      n.preamp_auto = true;
    });
    if (!ok) return false;
    $("peq-importado").hidden = true;
    elegir(primera.id);
    return true;
  }

  // ---------- Nombre del perfil y cambios sin guardar ----------

  // El perfil que suena se llama como el preset o el archivo del que salió.
  // Si después se toca, aparece «*» y «Guardar» (guarda el preset con ese
  // nombre). El nombre se recuerda entre sesiones mientras la EQ no cambie.
  const firma = (c) => JSON.stringify({
    b: c.bandas.map((b) => [b.tipo, b.frecuencia, b.ganancia_db, b.q, b.activa]),
    p: c.preamp_auto ? "auto" : c.preamp_db,
    g: c.grafica ? [c.grafica.activa, c.grafica.puntos] : null,
    f: c.filtros || "",
  });
  let firmaGuardada = "";
  function fijarNombre(nombre) {
    nombreEq = nombre || "";
    firmaGuardada = config ? firma(config) : "";
    // B era la versión guardada: al guardar o cargar otro perfil ya no tiene sentido; B vuelve a «Sin EQ».
    if (perfilB && perfilB.guardado) fijarB(null);
    try {
      localStorage.setItem("hifi-peq-nombre", JSON.stringify({ nombre: nombreEq, firma: firmaGuardada }));
    } catch (_) { /* sin almacenamiento: solo se pierde el nombre */ }
    // El nombre va con la EQ de la salida en uso (perfiles de escucha).
    // Después, la barra y el menú Perfil dicen dónde se pone solo ahora (escucha.js).
    invoke("peq_nombre", { nombre: nombreEq }).catch(() => {}).then(() => window.escuchaCargar && window.escuchaCargar());
    pintarCabecera();
  }
  function recordarNombre() {
    // Con perfiles de escucha, el nombre es el de la salida en uso.
    if (vista && vista.perfil) return nombreDeSalida(vista.perfil.nombre);
    try {
      const r = JSON.parse(localStorage.getItem("hifi-peq-nombre") || "null");
      if (r && config && r.firma === firma(config)) {
        nombreEq = r.nombre || "";
        firmaGuardada = r.firma;
      }
    } catch (_) { /* nada que recordar */ }
  }
  // El nombre de la EQ de la salida en uso. Hay cambios sin guardar si ya
  // no es igual que el preset de ese nombre.
  async function nombreDeSalida(nombre) {
    nombreEq = nombre || "";
    firmaGuardada = config ? firma(config) : "";
    pintarCabecera();
    if (!nombreEq) return;
    try {
      const p = (await invoke("peq_presets")).find((x) => x.nombre === nombreEq);
      if (p && config && nombreEq === nombre) {
        firmaGuardada = firma(p.config);
        pintarCabecera();
      }
      localStorage.setItem("hifi-peq-nombre", JSON.stringify({ nombre: nombreEq, firma: firmaGuardada }));
    } catch (_) { /* se queda como guardado */ }
  }
  // Al cambiar de salida, el motor ya suena con la EQ de la nueva: se muestra.
  if (window.__TAURI__ && window.__TAURI__.event) {
    window.__TAURI__.event.listen("peq-salida", async (e) => {
      try {
        const v = await invoke("peq_obtener");
        vista = v;
        frecuenciaVista = v.frecuencia_muestreo;
        config = structuredClone(v.config);
        await nombreDeSalida(v.perfil ? v.perfil.nombre : "");
        elegida = config.bandas.length ? config.bandas[0].id : null;
        if (abierto) {
          formaLista = "";
          repintar();
          histEmpezar();
        } else {
          pintarPreamp();
        }
        const p = e.payload || {};
        avisar(p.salida ? `EQ de ${p.salida}${p.nombre ? ` · ${p.nombre}` : ""}` : "EQ de esta salida");
      } catch (err) {
        avisar(String(err));
      }
    });
  }
  // Guardar está siempre en la barra: con nombre, se enciende al haber cambios; sin nombre, pide uno en el menú Perfil.
  let sucioVisto = null;
  function pintarCabecera() {
    if (!config) return;
    const cambios = firma(config) !== firmaGuardada, sucio = !!nombreEq && cambios;
    $("peq-nombre").textContent = nombreEq || "Sin nombre";
    $("peq-sucio").hidden = !sucio;
    const g = $("peq-guardar");
    g.disabled = !!nombreEq && !cambios;
    g.title = !nombreEq ? "Guardar como un perfil nuevo (Ctrl+S)" : cambios ? `Guardar los cambios en «${nombreEq}» (Ctrl+S)` : "Sin cambios que guardar";
    // B puede ser la versión guardada solo mientras haya cambios.
    if (sucio !== sucioVisto) {
      sucioVisto = sucio;
      pintarSelectorB();
    }
    histAnotar();
  }
  const abrirGuardarComo = () => pedirNombre("guardar", null, nombreEq);
  $("peq-guardar").addEventListener("click", (e) => {
    e.stopPropagation(); // si no, el clic cierra el menú del perfil, que pide el nombre
    guardar();
  });
  async function guardar() {
    if (!config) return;
    if (!nombreEq) return abrirGuardarComo();
    if (firma(config) === firmaGuardada) return avisar("Sin cambios que guardar");
    try {
      await enviar(true);
      const lista = await invoke("peq_guardar_preset", { nombre: nombreEq });
      fijarNombre(nombreEq);
      pintarPresets(lista);
      avisar(`Perfil «${nombreEq}» guardado`);
    } catch (err) {
      avisar(String(err));
    }
  }

  // ---------- Deshacer y rehacer ----------
  // Cada cambio de las bandas, el preamp o la curva queda en el historial (los que llegan seguidos, como un
  // arrastre, cuentan como uno). Deshacer pasa por el mismo aviso de subida de volumen que el resto.
  let hist = [], histI = -1, histT = null, histPausa = false;
  const instantanea = (c) => JSON.stringify({ bandas: c.bandas, preamp_auto: c.preamp_auto, preamp_db: c.preamp_db, grafica: c.grafica, filtros: c.filtros });
  function histEmpezar() {
    clearTimeout(histT);
    hist = config ? [instantanea(config)] : [];
    histI = hist.length - 1;
    pintarHist();
  }
  function histAnotar() {
    if (!config || histPausa || histI < 0) return;
    clearTimeout(histT);
    histT = setTimeout(histFijar, AGRUPAR_CAMBIOS_MS);
  }
  function histFijar() {
    clearTimeout(histT);
    if (!config || histI < 0) return;
    if (arrastre) { histT = setTimeout(histFijar, AGRUPAR_CAMBIOS_MS); return; }
    const s = instantanea(config);
    if (hist[histI] === s) return;
    hist = hist.slice(0, histI + 1);
    hist.push(s);
    if (hist.length > HIST_MAX) hist.shift();
    histI = hist.length - 1;
    pintarHist();
  }
  function pintarHist() {
    $("peq-deshacer").disabled = histI <= 0;
    $("peq-rehacer").disabled = histI < 0 || histI >= hist.length - 1;
  }
  async function histIr(d) {
    if (histPausa || arrastre) return;
    histFijar();
    const k = histI + d;
    if (k < 0 || k >= hist.length) return;
    const antes = JSON.parse(hist[k]);
    histPausa = true;
    try {
      const ok = await aplicarSeguro(d < 0 ? "Deshacer" : "Rehacer", (n) => {
        Object.assign(n, antes);
        if (!("filtros" in antes)) delete n.filtros;
      });
      if (ok) histI = k;
    } finally {
      histPausa = false;
    }
    pintarHist();
  }
  $("peq-deshacer").addEventListener("click", () => histIr(-1));
  $("peq-rehacer").addEventListener("click", () => histIr(1));

  // Atajos con el PEQ a la vista: Ctrl+Z / Ctrl+Y (o Ctrl+Mayús+Z), Ctrl+S guarda (Ctrl+Mayús+S: guardar como)
  // y Supr quita la banda elegida. Escribiendo en una casilla, Ctrl+Z es el de la casilla.
  document.addEventListener("keydown", (e) => {
    if (!abierto || $("peq").hidden || document.querySelector("dialog[open]")) return;
    const t = e.target;
    const escribe = t.isContentEditable || t.tagName === "TEXTAREA" || (t.tagName === "INPUT" && !["range", "checkbox", "radio", "button"].includes(t.type));
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "s") {
        e.preventDefault();
        if (e.shiftKey) abrirGuardarComo(); else guardar();
      } else if (!escribe && k === "z" && !e.shiftKey) {
        e.preventDefault();
        histIr(-1);
      } else if (!escribe && (k === "y" || (k === "z" && e.shiftKey))) {
        e.preventDefault();
        histIr(1);
      }
      return;
    }
    if (e.key === "Delete" && !escribe && !e.repeat && banda() && !t.closest("#peq-presets, #peq-autoeq-panel, .caja")) {
      e.preventDefault();
      quitar();
    }
  });

  // ---------- Abrir / cerrar ----------

  // La pantalla del PEQ es una vista de la consola (consola.js).
  async function abrir() {
    abierto = true;
    if (window.consolaVista) window.consolaVista("peq");
    try {
      adoptar(await invoke("peq_obtener"));
      config = structuredClone(vista.config);
      if (!nombreEq) recordarNombre();
      formaLista = "";
      repintar();   // (si la banda elegida ya no está, elige la primera)
      histEmpezar();
    } catch (e) {
      avisar(String(e));
    }
    cargarObjetivos();
  }
  function cerrar() {
    if (!abierto) return;
    if (window.consolaVista) window.consolaVista(null);
    else alSalir();
  }
  // La consola avisa al cambiar a otra vista.
  function alSalir() {
    abierto = false;
    ampliar(false);
    if (ab && ab.lado === "a") pedirAB(null);
    $("peq-presets").hidden = true;
    cerrarExportar();
    $("peq-autoeq-panel").hidden = true;
  }
  window.peqAbrir = abrir;
  // Atajo desde fuera (la ruta de señal): abre el ecualizador y señala un control, desplegando su menú si hace falta.
  window.peqIrA = async (id) => {
    window.cerrarPops();
    if (!abierto) await abrir();
    const control = $(id), menu = control.closest(".mb.plegado");
    if (menu) menu.querySelector(":scope > button.banda").click();
    senalarAjuste(control);
  };
  window.peqCerrar = cerrar;
  window.peqAlSalir = alSalir;
  window.peqActivado = () => (config ? !!config.activado : null);
  // Encender/apagar el ecualizador desde fuera (menú de la bandeja), por el
  // mismo camino que el interruptor: con el aviso de salto de volumen.
  window.peqPonerActivado = async (activado) => {
    if (!config || !vista) return false;
    if (!!config.activado === activado) return true;
    return aplicarSeguro(activado ? "Activar el ecualizador" : "Apagar el ecualizador", (n) => (n.activado = activado));
  };
  // Lo que suena, para la curva de la ventanita de la ruta de señal (ruta.js).
  window.peqResumen = () => (vista && config ? {
    nombre: nombreEq, activado: !!config.activado, bandas: config.bandas, frecuencias: vista.frecuencias, total_db: vista.total_db,
    preamp_db: desplazamiento(), auto: !!config.preamp_auto, grafica: !!(config.grafica && config.grafica.activa),
  } : null);
  $("peq-volver").addEventListener("click", cerrar);

  // Al arrancar: si la EQ está encendida (luz de la tecla PEQ) y su nombre.
  (async () => {
    try {
      const v = await invoke("peq_obtener");
      if (config) return;
      adoptar(v);
      config = structuredClone(v.config);
      recordarNombre();
      pintarPreamp();
    } catch (_) { /* el motor aún no responde: ya se leerá al abrir */ }
  })();
  new ResizeObserver(() => dibujarYa()).observe(lienzo);

  // Si cambia la frecuencia de muestreo de lo que suena, las curvas se
  // recalculan para esa frecuencia.
  // También si el motor termina de medir el preamp automático.
  const clavePreamp = (a) => (a ? `${a.firma}|${a.db}|${a.analizando}|${a.pico_db}|${a.album}` : "");
  let preampVisto = "";
  window.peqAlSondear = async (estado) => {
    if (Date.now() > abHasta) {
      const nuevo = estado.comparacion || null;
      if (JSON.stringify(nuevo) !== JSON.stringify(ab)) {
        ab = nuevo;
        pintarAB();
        dibujar();
      }
    }
    if (!abierto || !vista || enVuelo) return;
    const f = estado.frecuencia_peq || estado.frecuencia || frecuenciaVista;
    const clave = clavePreamp(estado.preamp_auto);
    if (f !== frecuenciaVista || clave !== preampVisto) {
      frecuenciaVista = f;
      preampVisto = clave;
      try {
        adoptar(await invoke("peq_obtener"));
        dibujar();
        pintarPreamp();
      } catch (e) {
        console.error(e);
      }
    }
  };
})();
