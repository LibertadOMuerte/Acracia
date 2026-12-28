// Mapa de la biblioteca en la barra de arriba, hecho con
// caracteres como la línea [████▒░░░] del recorrido de abajo: «▓▓▓▒░░▓▓». Una celda por disco en el orden de la rejilla (si no caben, cada celda junta
// varios; si sobran celdas, un disco ocupa varias), en el color de su portada, con una trama según cuántos de sus
// discos pasan el filtro: ▓ la mitad o más, ▒ alguno, ░ ninguno (apagada al 38 %). Lo que se ve en la rejilla lleva
// el fondo un punto más claro y una raya de ceniza al pie marca el disco que suena. Clic: la rejilla va a ese
// disco (o al más cercano que pase el filtro). Los datos los da consola.js (window.mapaBiblioteca) y los colores salen
// de las miniaturas que ya cargó la rejilla (portadas.js); mientras no llega la portada de un disco, va en el color de
// su trama.
// Los colores se guardan entre sesiones, así el mapa sale igual al abrir sin cargar ninguna portada. Se
// rehacen con cada miniatura que carga la rejilla al navegar, y los discos que trae un escaneo se colorean solos poco
// a poco, una portada cada vez y solo con la interfaz libre.
"use strict";

(function () {
  const GLIFO = Object.freeze({ mayoria: "▓", algunos: "▒", ninguno: "░" });
  const MAYORIA = 0.5;           // desde esta fracción de discos que pasan, la celda va en ▓
  const OPACIDAD_FUERA = 38;     // %: una celda sin ningún disco que pase, apagada como lo vacío de las barras
  const MUESTRA_PX = 8;          // la portada se reduce a 8×8 para sacar su color
  const PESO_MINIMO = 0.05;      // hasta lo gris cuenta un poco: una portada sin color da su gris medio
  const CLAVE_GUARDADO = "hifi-mapa-colores";  // en localStorage: { version, albumes: { clave del álbum → estado } }
  const VERSION_GUARDADO = 1;
  const GUARDAR_COLORES_MS = 2000;             // se juntan los colores que llegan seguidos en una sola escritura
  const REPOSO_MAPA_MS = 300;                 // evitar serializar toda la colección durante el desplazamiento
  // Estado de un álbum en lo guardado: su color (texto CSS) o uno de estos.
  const ESTADO = Object.freeze({
    sinColor: 0,                 // aún no se sabe o no tiene portada: va en el color de su trama
    pendiente: 1,                // llegó con un escaneo: se saca su color en segundo plano
  });

  const mapa = $("sup-mapa"), fila = mapa.querySelector(".asc");
  const contenedor = $("albumes");
  const colores = new Map();     // id de la portada → color CSS (o ESTADO.sinColor), ya mirado en esta sesión
  const porPortada = new Map();
  let celdas = [];
  let inicioAnterior, finAnterior, suenaAnterior;
  let orden, filtro;
  let indices = new Map();
  let anchoPendiente = true;
  let cantidad = 0;
  let pedido = 0;
  let claveDePortada = new Map(); // id de la portada → clave de su álbum, de toda la colección

  // ---------- colores guardados ----------
  // null: nunca se guardó (primera vez con esta función): los álbumes que hay se dan por conocidos sin cargar nada.
  const guardados = (() => {
    try {
      const d = JSON.parse(localStorage.getItem(CLAVE_GUARDADO) || "null");
      return d && d.version === VERSION_GUARDADO && d.albumes ? new Map(Object.entries(d.albumes)) : null;
    } catch {
      return null;
    }
  })();
  const memoria = guardados || new Map();
  let conocida = guardados !== null;
  let guardarT = 0;
  let ultimoScroll = -Infinity;
  function guardarEnReposo() {
    const espera = REPOSO_MAPA_MS - (performance.now() - ultimoScroll);
    if (espera > 0) guardarT = setTimeout(guardarEnReposo, espera);
    else guardar();
  }
  function guardar() {
    clearTimeout(guardarT);
    guardarT = 0;
    try {
      localStorage.setItem(CLAVE_GUARDADO, JSON.stringify({ version: VERSION_GUARDADO, albumes: Object.fromEntries(memoria) }));
    } catch (e) {
      console.error("Colores del mapa", e);
    }
  }
  const guardarLuego = () => { if (!guardarT) guardarT = setTimeout(guardarEnReposo, GUARDAR_COLORES_MS); };
  const colorGuardado = (clave) => {
    const v = memoria.get(clave);
    return typeof v === "string" ? v : null;
  };

  // Con cada colección: los álbumes que no estaban quedan pendientes y los que ya no están se olvidan.
  function conocerColeccion(todos) {
    if (!todos.length) return;   // la colección vacía de paso mientras se rehace no borra lo guardado
    const nuevo = conocida ? ESTADO.pendiente : ESTADO.sinColor;
    let cambio = !conocida;
    colaRelleno = [];
    for (const a of todos) {
      if (!memoria.has(a.clave)) {
        memoria.set(a.clave, nuevo);
        cambio = true;
      }
      if (memoria.get(a.clave) === ESTADO.pendiente) colaRelleno.push(a);
    }
    for (const clave of memoria.keys()) {
      if (!indices.has(clave)) {
        memoria.delete(clave);
        cambio = true;
      }
    }
    conocida = true;
    if (cambio) guardarLuego();
    colaRelleno.reverse(); // consumir desde el final en orden de biblioteca
    rellenarSiguiente();
  }

  // Un color nuevo de una portada: se guarda para su álbum y se pinta en sus celdas. Una portada que esta vez no
  // llega (sin portada o con error al leerla) no borra el color que ya se sabía.
  function aprender(id, color) {
    colores.set(id, color);
    const clave = claveDePortada.get(id);
    const conservar = color === ESTADO.sinColor && colorGuardado(clave) !== null;
    if (clave != null && !conservar && memoria.get(clave) !== color) {
      memoria.set(clave, color);
      guardarLuego();
    }
    if (color !== ESTADO.sinColor) for (const c of porPortada.get(id) || []) aplicarColor(c, color);
  }

  // Relleno de los álbumes pendientes: una portada cada vez, cuando la interfaz no tiene nada que hacer.
  let colaRelleno = [];
  let rellenando = false;
  let generacion = 0;            // cambia al releer la biblioteca: lo que llegue de antes no cuenta
  function rellenarSiguiente() {
    if (rellenando || !colaRelleno.length) return;
    rellenando = true;
    requestIdleCallback(async () => {
      // Una recarga puede vaciar la cola antes de que se ejecute este turno.
      const a = colaRelleno.pop(), deEsta = generacion;
      try {
        if (!a) return;
        const id = window.idPortadaAlbum(a);
        if (memoria.get(a.clave) === ESTADO.pendiente && !colores.has(id)) {
          const color = await portadas.conMiniatura(id, img => (img ? colorDeImagen(img) : ESTADO.sinColor));
          if (deEsta === generacion) aprender(id, color);
        }
      } catch (e) {
        console.error("Color del mapa", a.clave, e);
      } finally {
        rellenando = false;
        rellenarSiguiente();
      }
    });
  }

  // Color de una portada: la media de sus puntos pesando más los de color vivo (saturación × brillo).
  const muestra = document.createElement("canvas");
  muestra.width = muestra.height = MUESTRA_PX;
  const gm = muestra.getContext("2d", { willReadFrequently: true });
  function colorDeImagen(img) {
    gm.clearRect(0, 0, MUESTRA_PX, MUESTRA_PX);
    gm.drawImage(img, 0, 0, MUESTRA_PX, MUESTRA_PX);
    const d = gm.getImageData(0, 0, MUESTRA_PX, MUESTRA_PX).data;
    let r = 0, v = 0, b = 0, total = 0;
    for (let i = 0; i < d.length; i += CANALES_RGBA) {
      const mx = Math.max(d[i], d[i + 1], d[i + 2]), mn = Math.min(d[i], d[i + 1], d[i + 2]);
      const peso = (mx ? (mx - mn) / mx : 0) * (mx / CANAL_MAX) + PESO_MINIMO;
      r += d[i] * peso;
      v += d[i + 1] * peso;
      b += d[i + 2] * peso;
      total += peso;
    }
    return `rgb(${Math.round(r / total)} ${Math.round(v / total)} ${Math.round(b / total)})`;
  }
  function aplicarColor(c, color) {
    c.nodo.style.color = c.pasan ? color : "color-mix(in srgb, " + color + " " + OPACIDAD_FUERA + "%, transparent)";
  }

  // Una portada puede dar color a varias celdas o a ninguna; su color se guarda igual para la próxima vez.
  // `img` es undefined si aún no ha llegado y null si el álbum no tiene portada.
  function colorDisponible(id, img) {
    if (img === undefined || colores.has(id) || !claveDePortada.has(id)) return;
    aprender(id, img ? colorDeImagen(img) : ESTADO.sinColor);
  }

  // Ancho de una celda, medido con la letra real.
  function anchoCelda() {
    const prueba = document.createElement("i");
    prueba.textContent = GLIFO.mayoria;
    fila.appendChild(prueba);
    const ancho = prueba.getBoundingClientRect().width;
    prueba.remove();
    return ancho;
  }

  // Solo hay que distribuir de nuevo los álbumes al cambiar la colección,
  // el filtro o el ancho. Los filtrados conservan el orden de la colección.
  function distribuir({ todos, filtrados }) {
    if (orden !== todos) {
      orden = todos;
      indices = new Map();
      claveDePortada = new Map();
      todos.forEach((a, i) => {
        indices.set(a.clave, i);
        claveDePortada.set(window.idPortadaAlbum(a), a.clave);
      });
      conocerColeccion(todos);
    }
    filtro = filtrados;
    celdas = [];
    porPortada.clear();
    const posiciones = filtrados.map(a => indices.get(a.clave));
    const n = todos.length;
    let primero = 0;
    const numCeldas = n ? cantidad : 0;
    for (let k = 0; k < numCeldas; k++) {
      const desde = Math.floor(k * n / cantidad);
      const hasta = Math.max(desde + 1, Math.floor((k + 1) * n / cantidad));
      while (primero < posiciones.length && posiciones[primero] < desde) primero++;
      let fin = primero;
      while (fin < posiciones.length && posiciones[fin] < hasta) fin++;
      const pasan = fin - primero;
      const fraccion = pasan / (hasta - desde);
      const album = pasan ? filtrados[primero] : todos[desde];
      // Si la celda está vacía, se elige el vecino más próximo. En empate gana el anterior.
      const izquierda = primero > 0 ? desde - posiciones[primero - 1] : Infinity;
      const derecha = primero < posiciones.length ? posiciones[primero] - hasta + 1 : Infinity;
      const destino = pasan || derecha < izquierda ? primero : primero - 1;
      const nodo = document.createElement("i");
      nodo.textContent = fraccion >= MAYORIA ? GLIFO.mayoria : pasan ? GLIFO.algunos : GLIFO.ninguno;
      nodo.dataset.k = k;
      const c = { desde, hasta, pasan, destino, nodo };
      celdas.push(c);
      const id = window.idPortadaAlbum(album);
      if (!porPortada.has(id)) {
        porPortada.set(id, []);
        colorDisponible(id, portadas.consultarMiniatura(id));
      }
      porPortada.get(id).push(c);
      aplicarColor(c, colores.get(id) || colorGuardado(album.clave) || window.colorTramaAlbum(album));
    }
    fila.replaceChildren(...celdas.map(c => c.nodo));
  }

  function pintar() {
    pedido = 0;
    if (!mapa.clientWidth) return;
    const m = window.mapaBiblioteca();
    if (anchoPendiente) {
      const ancho = anchoCelda();
      cantidad = ancho ? Math.max(1, Math.floor(mapa.clientWidth / ancho)) : 0;
      anchoPendiente = false;
    }
    const cambio = m.todos !== orden || m.filtrados !== filtro || (m.todos.length && cantidad !== celdas.length);
    if (cambio) distribuir(m);
    const inicio = indices.get(m.vistos[0]?.clave);
    const fin = indices.get(m.vistos.at(-1)?.clave);
    const suena = indices.get(m.suena);
    if (!cambio && inicio === inicioAnterior && fin === finAnterior && suena === suenaAnterior) return;
    inicioAnterior = inicio;
    finAnterior = fin;
    suenaAnterior = suena;
    for (const c of celdas) {
      c.nodo.classList.toggle("ve", c.desde <= fin && c.hasta > inicio);
      c.nodo.classList.toggle("sn", c.desde <= suena && c.hasta > suena);
    }
  }
  const pedir = () => { if (!pedido) pedido = requestAnimationFrame(pintar); };
  const medir = () => { anchoPendiente = true; pedir(); };

  mapa.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const i = e.target.closest("i[data-k]");
    const c = i && celdas[Number(i.dataset.k)];
    // buscando, la rejilla va por parecido y no en el orden del mapa: se busca el disco por su clave
    const pos = c && c.destino >= 0 ? window.posicionAlbum(filtro[c.destino].clave) : null;
    if (pos != null) window.irAlbum(pos, true);
  });

  // El color de la portada de un álbum si ya se conoce (de esta sesión o guardado), o null: la rejilla lo usa
  // mientras llega la miniatura.
  window.colorPortadaConocido = (a) => {
    const color = colores.get(window.idPortadaAlbum(a));
    return typeof color === "string" ? color : colorGuardado(a.clave);
  };

  // El mapa aprovecha las miniaturas ya decodificadas sin volver a pedirlas.
  portadas.alLlegar(colorDisponible);
  portadas.alLimpiar(() => {
    generacion++;
    colaRelleno = [];
    colores.clear();
    porPortada.clear();
    claveDePortada = new Map();
    orden = filtro = null;
    pedir();
  });
  window.addEventListener("pagehide", () => { if (guardarT) guardar(); });
  contenedor.addEventListener("scroll", () => {
    ultimoScroll = performance.now();
    pedir();
  }, { passive: true });
  for (const ev of ["coleccion", "suena"]) contenedor.addEventListener(ev, pedir);
  document.fonts.ready.then(medir);
  new ResizeObserver(medir).observe(mapa);
  new ResizeObserver(pedir).observe(contenedor);
  new MutationObserver(pedir).observe(contenedor, { attributes: true, attributeFilter: ["hidden"] });
  pedir();
})();
