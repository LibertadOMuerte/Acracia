"use strict";
// Ventana del álbum. Al abrir un disco de la rejilla, un marco crece desde su portada hasta llenar la pantalla, como
// al abrir una ventana en los Windows viejos, y deja una estela de contornos. Se queda en negro solo lo que tarde en
// prepararse el álbum (si tarda, un cursor █ parpadea dentro); en cuanto está, se dibuja de arriba abajo, línea a
// línea, con una raya de barrido en el color de la interfaz. Al volver a la biblioteca, el mismo marco se encoge hasta
// la portada. Dura lo que la espera (o ABRE_MS si el álbum ya estaba listo) más DIBUJA_MS.
// Todo lo que se mueve va con transform u opacity: lo anima el compositor aunque el hilo principal esté cargando.
(() => {
  const VENTANA = Object.freeze({
    ABRE_MS: 80,               // el marco crece de la portada a la pantalla
    CIERRA_MS: 70,             // y se encoge al volver
    PASOS: 4,                  // a saltos, como el zoom de las ventanas viejas
    ESTELA_MS: 40,             // lo que queda cada contorno que deja atrás
    DIBUJA_MS: 90,             // de arriba abajo, línea a línea
    LINEA_PX: 18,              // alto de cada línea que se dibuja
    CURSOR_TRAS_MS: 100,       // si la carga tarda más que esto, sale el cursor
    PARPADEO_MS: 530,          // medio ciclo del cursor
    RESPALDO_MS: 2000,         // pase lo que pase, a este tiempo se quita
  });

  const caja = (r) => ({ left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
  const mezcla = (a, b, t) => ({
    left: a.left + (b.left - a.left) * t, top: a.top + (b.top - a.top) * t,
    width: a.width + (b.width - a.width) * t, height: a.height + (b.height - a.height) * t,
  });
  const cuadro = () => new Promise((listo) => requestAnimationFrame(listo));
  const pieza = (padre, clase, estilo = {}) => {
    const e = document.createElement("div");
    e.className = clase;
    Object.assign(e.style, estilo);
    padre.append(e);
    return e;
  };

  // El marco: fondo negro y cuatro rayas puestas en «grande» y llevadas con transform desde/hasta «chica».
  // crece: de chica a grande; si no, de grande a chica. Devuelve el elemento y cuándo acaba (estela incluida).
  function marco(chica, grande, crece, duraMs) {
    const m = pieza(document.body, "ventana-album");
    Object.assign(m.style, caja(grande));
    const sx = chica.width / grande.width, sy = chica.height / grande.height;
    const x1 = chica.left - grande.left, y1 = chica.top - grande.top;
    const x2 = chica.left + chica.width - (grande.left + grande.width), y2 = chica.top + chica.height - (grande.top + grande.height);
    const ops = { duration: duraMs, easing: `steps(${VENTANA.PASOS}, ${crece ? "end" : "start"})`, fill: crece ? "backwards" : "forwards" };
    const mover = (e, desde) => {
      const k = [{ transform: desde }, { transform: "none" }];
      return e.animate(crece ? k : k.reverse(), ops).finished;
    };
    const acaba = Promise.all([
      mover(pieza(m, "fondo"), `translate(${x1}px, ${y1}px) scale(${sx}, ${sy})`),
      mover(pieza(m, "raya horizontal arriba"), `translate(${x1}px, ${y1}px) scaleX(${sx})`),
      mover(pieza(m, "raya horizontal abajo"), `translate(${x1}px, ${y2}px) scaleX(${sx})`),
      mover(pieza(m, "raya vertical izquierda"), `translate(${x1}px, ${y1}px) scaleY(${sy})`),
      mover(pieza(m, "raya vertical derecha"), `translate(${x2}px, ${y1}px) scaleY(${sy})`),
    ]);
    // estela: cada sitio que deja el marco se queda un instante como contorno tenue
    const paso = duraMs / VENTANA.PASOS, total = duraMs + VENTANA.ESTELA_MS;
    for (let k = 0; k < VENTANA.PASOS; k++) {
      const r = mezcla(chica, grande, crece ? k / VENTANA.PASOS : 1 - k / VENTANA.PASOS);
      const e = pieza(m, "estela", caja({ left: r.left - grande.left, top: r.top - grande.top, width: r.width, height: r.height }));
      const sale = ((crece ? k + 1 : k) * paso) / total, se = Math.min(1, sale + VENTANA.ESTELA_MS / total);
      e.animate([{ opacity: 0, offset: 0 }, { opacity: 0, offset: sale }, { opacity: 1, offset: sale },
        { opacity: 1, offset: se }, { opacity: 0, offset: se }, { opacity: 0, offset: 1 }], { duration: total, fill: "both" });
    }
    return { m, acaba, total };
  }

  let abierta = null;   // la ventana que se está abriendo (solo una)
  function cancelar() {
    abierta?.quitar();
  }

  // desde: rectángulo de la portada pulsada; hasta: el de la pantalla; tapar: lo que hay en la pantalla, que no se
  // vea detrás del marco si el álbum llega antes de que el marco la llene. Devuelve { lista } para avisar de que el
  // álbum ya está pintado debajo.
  function abrir(desde, hasta, tapar) {
    cancelar();
    const { m, acaba: lleno } = marco(desde, hasta, true, VENTANA.ABRE_MS);
    let estaLleno = false, quitada = false, avisar, esperaCursor;
    const lista = new Promise((listo) => { avisar = listo; });
    const quitar = () => {
      if (quitada) return;
      quitada = true;
      clearTimeout(respaldo);
      clearTimeout(esperaCursor);
      avisar();
      m.remove();
      tapar.classList.remove("tapada");
      if (abierta && abierta.m === m) abierta = null;
    };
    abierta = { m, quitar };
    const respaldo = setTimeout(quitar, VENTANA.RESPALDO_MS);

    // si la carga tarda, un cursor dentro de la ventana
    let cursor = null;
    lleno.then(() => {
      if (quitada) return;
      estaLleno = true;
      esperaCursor = setTimeout(() => {
        cursor = pieza(m, "cursor-carga");
        cursor.textContent = "█";
        cursor.animate([{ opacity: 1, offset: 0 }, { opacity: 1, offset: 0.5 }, { opacity: 0, offset: 0.5 }, { opacity: 0, offset: 1 }],
          { duration: 2 * VENTANA.PARPADEO_MS, iterations: Infinity });
      }, VENTANA.CURSOR_TRAS_MS);
    });

    Promise.all([lleno, lista]).then(async () => {
      if (quitada) return;
      clearTimeout(esperaCursor);
      await cuadro();                         // el álbum ya pintado debajo
      if (quitada) return;
      if (cursor) cursor.remove();
      // franjas negras de una línea de alto que se quitan de arriba abajo; la raya de barrido va en el borde
      const n = Math.ceil(hasta.height / VENTANA.LINEA_PX);
      const franjas = Array.from({ length: n }, (_, i) => pieza(m, "franja",
        caja({ left: 0, top: i * VENTANA.LINEA_PX, width: hasta.width, height: Math.min(VENTANA.LINEA_PX, hasta.height - i * VENTANA.LINEA_PX) })));
      const barrido = pieza(m, "barrido");
      tapar.classList.remove("tapada");
      m.querySelector(".fondo").remove();     // el marco sigue encima mientras se dibuja
      const t0 = performance.now();
      let quitadas = 0;
      await new Promise((fin) => {
        const paso = (ahora) => {
          if (quitada) return fin();
          const hastaAqui = Math.min(n, Math.ceil(((ahora - t0) / VENTANA.DIBUJA_MS) * n));
          while (quitadas < hastaAqui) franjas[quitadas++].remove();
          barrido.style.top = `${quitadas * VENTANA.LINEA_PX}px`;
          if (quitadas < n) requestAnimationFrame(paso);
          else fin();
        };
        requestAnimationFrame(paso);
      });
      quitar();
    });

    return {
      lista: () => {
        if (quitada) return;
        if (!estaLleno) tapar.classList.add("tapada");
        avisar();
      },
    };
  }

  // Al volver a la biblioteca: hay que llamarla antes de que se pinte nada de la rejilla (desde, la pantalla del
  // álbum); hastaFn da luego, ya colocada la rejilla, el rectángulo de la portada o null si no se ve.
  async function cerrar(desde, hastaFn) {
    cancelar();
    const tapa = pieza(document.body, "ventana-album");
    Object.assign(tapa.style, caja(desde));
    pieza(tapa, "fondo");
    await cuadro();
    const hasta = hastaFn();
    if (!hasta) {
      tapa.remove();
      return;
    }
    const { m, total } = marco(hasta, desde, false, VENTANA.CIERRA_MS);
    tapa.remove();
    setTimeout(() => m.remove(), total);
  }

  window.ventanaAlbum = Object.freeze({ abrir, cerrar, cancelar });
})();
