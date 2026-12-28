// Portadas de los álbumes: las pide al backend en bytes (sin base64), las decodifica ya reducidas fuera
// del hilo de la interfaz y las guarda en memoria. Las usan la rejilla de álbumes, el álbum abierto y la
// tabla de pistas; cada vista decide qué necesita y cómo se ve un álbum sin portada. Las miniaturas llegan ya
// reducidas y guardadas en disco por el backend (biblioteca/miniaturas.rs): pasada la primera vez, abrir la
// biblioteca no vuelve a leer las portadas enteras.
"use strict";

const MIB = 1024 * 1024;

// Miniaturas (rejilla, «Otros discos» y tabla): cuadradas, y cuántas caben en memoria.
const MINIATURA_LADO_PX = 224;
const MAX_MINIATURAS = 240;
const PRESUPUESTO_MINIATURAS = 48 * MIB;
// Álbum abierto: el alto basta para la etiqueta del disco (256 px) y el cuadrito (96 px).
const IMAGEN_ALTO_PX = 512;
const MAX_IMAGENES = 8;
const PRESUPUESTO_IMAGENES = 24 * MIB;
const BYTES_POR_PIXEL_RGBA = 4;
const CALIDAD_REDUCCION = "high";
const CARGAS_SIMULTANEAS = 4; // las miniaturas ya llegan reducidas del disco: pesan poco
// Lado del lienzo de una portada que aún no ha llegado (no se ve: lo tapa el fondo).
const LIENZO_VACIO_PX = 1;

const portadas = (() => {
  // LRU por coste estimado. Las peticiones a la vez de una misma clave comparten la promesa.
  // `liberar`, si se da, recibe cada valor que sale de la caché.
  function cacheAcotada(maximo, presupuesto, coste, liberar = null) {
    const guardadas = new Map(), enCurso = new Map();
    let peso = 0;
    function get(clave) {
      const entrada = guardadas.get(clave);
      if (!entrada) return undefined;
      guardadas.delete(clave);
      guardadas.set(clave, entrada);
      return entrada.valor;
    }
    function borrar(clave) {
      const previa = guardadas.get(clave);
      if (!previa) return;
      peso -= previa.bytes;
      guardadas.delete(clave);
      if (liberar && previa.valor != null) liberar(previa.valor);
    }
    function set(clave, valor) {
      borrar(clave);
      const bytes = valor == null ? 0 : coste(valor);
      if (bytes > presupuesto) {
        if (liberar && valor != null) liberar(valor);
        return;
      }
      while (guardadas.size >= maximo || peso + bytes > presupuesto) borrar(guardadas.keys().next().value);
      guardadas.set(clave, { valor, bytes });
      peso += bytes;
    }
    function pedir(clave, cargar) {
      const valor = get(clave);
      if (valor !== undefined) return Promise.resolve(valor);
      if (enCurso.has(clave)) return enCurso.get(clave);
      const tarea = Promise.resolve().then(cargar).then((dato) => {
        if (enCurso.get(clave) !== tarea) {
          // Terminó después de releer la biblioteca. Nadie debe pintar esos píxeles.
          if (dato != null) liberar?.(dato);
          return null;
        }
        set(clave, dato);
        return dato;
      }).finally(() => { if (enCurso.get(clave) === tarea) enCurso.delete(clave); });
      enCurso.set(clave, tarea);
      return tarea;
    }
    function clear() {
      for (const clave of [...guardadas.keys()]) borrar(clave);
      enCurso.clear();
      peso = 0;
    }
    return { get, consultar: clave => guardadas.get(clave)?.valor, has: clave => guardadas.has(clave), pedir, clear };
  }

  const costeBitmap = (img) => img.width * img.height * BYTES_POR_PIXEL_RGBA;
  // Las miniaturas solo se dibujan desde la caché, así que al salir de ella se pueden cerrar. Las imágenes
  // grandes no: quien las pidió las usa después de recibirlas.
  const miniaturas = cacheAcotada(MAX_MINIATURAS, PRESUPUESTO_MINIATURAS, costeBitmap, (img) => img.close());
  const imagenes = cacheAcotada(MAX_IMAGENES, PRESUPUESTO_IMAGENES, costeBitmap);

  // Bytes de la portada de una pista, o null si no tiene. Por el protocolo IPC llegan como ArrayBuffer; si
  // WebView2 tuviera que usar el canal de respaldo (postMessage), Tauri los manda como lista de números.
  // `comando`: "portada_binaria" (la portada entera) o "portada_miniatura" (reducida y guardada en disco).
  async function bytesDe(id, comando) {
    const datos = await invoke(comando, { id: Number(id) }).catch(() => null);
    if (datos instanceof ArrayBuffer) return datos.byteLength ? datos : null;
    if (Array.isArray(datos) && datos.length) return new Uint8Array(datos);
    return null;
  }
  async function decodificada(id, tamano, comando = "portada_binaria") {
    const bytes = await bytesDe(id, comando);
    return bytes ? createImageBitmap(new Blob([bytes]), { ...tamano, resizeQuality: CALIDAD_REDUCCION }).catch(() => null) : null;
  }

  const TAMANO_MINIATURA = Object.freeze({ resizeWidth: MINIATURA_LADO_PX, resizeHeight: MINIATURA_LADO_PX });
  // Miniatura cuadrada de la pista `id` (ImageBitmap, o null si no tiene portada).
  const deMiniatura = (id) => decodificada(id, TAMANO_MINIATURA, "portada_miniatura");
  const miniatura = (id) => miniaturas.pedir(id, () => deMiniatura(id));
  // Para quien solo necesita mirar la miniatura una vez (el color del mapa): `usar(img)` recibe la de la caché
  // si está o una decodificada aparte, que se cierra después; no ocupa sitio en la caché ni cambia su orden.
  async function conMiniatura(id, usar) {
    const guardada = miniaturas.consultar(id);
    if (guardada !== undefined) return usar(guardada);
    const suelta = await deMiniatura(id);
    try { return usar(suelta); } finally { suelta?.close(); }
  }
  // Imagen del álbum abierto: solo se fija el alto para conservar la proporción.
  const imagen = (id) => imagenes.pedir(id, () => decodificada(id, { resizeHeight: IMAGEN_ALTO_PX }));
  // La portada a su tamaño, para verla en grande: no se guarda (quien la pide la suelta al cerrar).
  const original = (id) => decodificada(id, {});

  // Pinta en `lienzo` la miniatura de la pista `id` si ya está en memoria; si no tiene portada, llama a
  // `sinPortada(g, lado)` (si se da). Devuelve false si aún no ha llegado.
  function pintar(lienzo, id, sinPortada = null) {
    const img = miniaturas.get(id);
    if (img === undefined) return false;
    if (lienzo.width !== MINIATURA_LADO_PX) lienzo.width = lienzo.height = MINIATURA_LADO_PX;
    const g = lienzo.getContext("2d");
    if (img) g.drawImage(img, 0, 0);
    else sinPortada?.(g, MINIATURA_LADO_PX);
    return true;
  }

  // ---------- cola de lo que se ve ----------
  // `pedirEnOrden(ids, quien)` sustituye lo pendiente de `quien` (la rejilla o la tabla, que pueden verse a la vez:
  // los discos y las canciones de una búsqueda) por esa lista, la más urgente primero; se cargan como mucho
  // CARGAS_SIMULTANEAS a la vez y a cada llegada se avisa a las funciones de `alLlegar` con su id.
  const avisos = new Set();
  const alVaciar = new Set();
  const pidiendo = new Set();
  const pedidas = new Map(); // quién pide → sus ids
  let cola = [];
  let cargando = 0;
  let generacion = 0; // cambia al vaciar: lo que llegue de antes no cuenta como pedido

  function pedirEnOrden(ids, quien = "rejilla") {
    pedidas.set(quien, ids);
    cola = [...new Set([...pedidas.values()].flat())].filter((id) => !pidiendo.has(id) && !miniaturas.has(id));
    avanzar();
  }
  function avanzar() {
    while (cargando < CARGAS_SIMULTANEAS && cola.length) {
      const id = cola.shift();
      if (pidiendo.has(id) || miniaturas.has(id)) continue;
      const deEsta = generacion;
      cargando++;
      pidiendo.add(id);
      miniatura(id).then((img) => {
        if (deEsta !== generacion) return;
        for (const aviso of avisos) aviso(id, img);
      }).catch((error) => console.error("Miniatura", id, error)).finally(() => {
        cargando--;
        if (deEsta === generacion) pidiendo.delete(id);
        avanzar();
      });
    }
  }

  // Lienzo para una portada que se pintará después.
  function lienzoVacio() {
    const c = document.createElement("canvas");
    c.width = c.height = LIENZO_VACIO_PX;
    return c;
  }

  // Al releer la biblioteca: las portadas pueden haber cambiado.
  function limpiar() {
    generacion++;
    miniaturas.clear();
    imagenes.clear();
    pidiendo.clear();
    pedidas.clear();
    cola = [];
    for (const aviso of alVaciar) aviso();
  }

  return {
    miniatura, imagen, original, pintar, lienzoVacio, pedirEnOrden, limpiar, conMiniatura,
    // El mapa solo consulta lo disponible, sin cargar ni cambiar la prioridad de la caché.
    consultarMiniatura: miniaturas.consultar,
    alLlegar: (fn) => avisos.add(fn),
    alLimpiar: (fn) => alVaciar.add(fn),
  };
})();
