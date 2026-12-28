// Diálogo «Opciones» (el engranaje de la pantalla, F10): pantalla (consola.js),
// carpetas de la biblioteca (app.js), salida, volumen con ASIO y arranque (los controles los manejan app.js y arranque.js) y las
// opciones de depuración, que se recuerdan en este equipo.
"use strict";

(() => {
  const MARGEN_APARTADO_PX = 6;       // al saltar a un apartado, queda este aire encima
  const TOLERANCIA_SCROLL_PX = 8;     // un apartado cuenta como «arriba» con este margen
  const TOLERANCIA_FINAL_PX = 2;      // el panel está al final con este margen
  const IGNORAR_SCROLL_MS = 150;      // el desplazamiento que provoca el árbol no cambia la marca
  const LECTURA_REPLAYGAIN_MS = 1000;

  const dialogo = $("dialogo-opciones");
  $("btn-opciones").addEventListener("click", () => dialogo.showModal());
  $("btn-cerrar-opciones").addEventListener("click", () => dialogo.close());

  // Árbol de secciones (como el Administrador de dispositivos): cada nodo
  // muestra su sección a la derecha; las hojas bajan a su apartado. Las
  // cajitas +/− pliegan una rama. Se recuerda la última sección.
  const arbol = $("op-arbol"), panel = $("op-panel");
  const CLAVE = "hifi-opciones-sec";
  let quieto = 0; // cuándo se movió el panel desde el árbol (ese scroll no cambia la marca)
  function ir(sec, sub, foco) {
    let hay = false;
    for (const s of panel.querySelectorAll(".op-sec")) {
      const es = s.dataset.sec === sec;
      s.hidden = !es;
      hay ||= es;
    }
    if (!hay) return ir("biblioteca", null, foco);
    for (const n of arbol.querySelectorAll("button.op-nodo")) {
      const es = n.dataset.sec === sec && (n.dataset.sub || null) === (sub || null);
      n.setAttribute("aria-current", String(es));
      n.tabIndex = es ? 0 : -1;
      if (es && foco) n.focus();
    }
    const li = arbol.querySelector(`li[data-sec="${sec}"]`);
    if (li) li.classList.remove("cerrado");
    const el = sub && $(sub);
    quieto = performance.now();
    panel.scrollTop = el ? Math.max(0, el.offsetTop - MARGEN_APARTADO_PX) : 0;
    try {
      localStorage.setItem(CLAVE, sec);
    } catch {}
  }
  arbol.addEventListener("click", (e) => {
    const mas = e.target.closest(".op-mas");
    if (mas) {
      mas.parentElement.classList.toggle("cerrado");
      return;
    }
    const n = e.target.closest("button.op-nodo");
    if (n) ir(n.dataset.sec, n.dataset.sub, false);
  });
  arbol.addEventListener("dblclick", (e) => {
    const n = e.target.closest("button.op-nodo");
    if (n && !n.dataset.sub) n.parentElement.classList.toggle("cerrado");
  });
  // Flechas: ↑/↓ recorren los nodos visibles; ← pliega (o sube al padre);
  // → despliega (o baja al primer hijo).
  arbol.addEventListener("keydown", (e) => {
    const n = e.target.closest("button.op-nodo");
    if (!n) return;
    const vis = [...arbol.querySelectorAll("button.op-nodo")].filter((b) => b.offsetParent);
    const i = vis.indexOf(n), li = n.parentElement;
    let otro = null;
    if (e.key === "ArrowDown") otro = vis[i + 1];
    else if (e.key === "ArrowUp") otro = vis[i - 1];
    else if (e.key === "Home") otro = vis[0];
    else if (e.key === "End") otro = vis[vis.length - 1];
    else if (e.key === "ArrowLeft") {
      if (!n.dataset.sub && !li.classList.contains("cerrado")) li.classList.add("cerrado");
      else if (n.dataset.sub) otro = arbol.querySelector(`li[data-sec="${n.dataset.sec}"] > button.op-nodo`);
    } else if (e.key === "ArrowRight") {
      if (!n.dataset.sub && li.classList.contains("cerrado")) li.classList.remove("cerrado");
      else if (!n.dataset.sub) otro = li.querySelector(":scope > ul button.op-nodo");
    } else return;
    e.preventDefault();
    e.stopPropagation(); // que ←/→ no muevan la pista que suena
    if (otro) ir(otro.dataset.sec, otro.dataset.sub, true);
  });
  // Al recorrer el panel con la rueda, se marca la hoja del apartado que
  // está arriba.
  panel.addEventListener("scroll", () => {
    if (performance.now() - quieto < IGNORAR_SCROLL_MS) return;
    const sec = panel.querySelector(".op-sec:not([hidden])");
    if (!sec) return;
    let cual = null;
    for (const s of sec.querySelectorAll(".op-sub")) if (s.offsetTop - MARGEN_APARTADO_PX <= panel.scrollTop + TOLERANCIA_SCROLL_PX) cual = s.id;
    const tope = panel.scrollTop + panel.clientHeight >= panel.scrollHeight - TOLERANCIA_FINAL_PX;
    if (tope) {
      const subs = sec.querySelectorAll(".op-sub");
      if (subs.length && panel.scrollTop > 0) cual = subs[subs.length - 1].id;
    }
    const actual = arbol.querySelector('button.op-nodo[aria-current="true"]');
    if (!actual || !actual.dataset.sub && !cual) return;
    if (actual.dataset.sub === cual || (!actual.dataset.sub && panel.scrollTop < TOLERANCIA_SCROLL_PX)) return;
    for (const b of arbol.querySelectorAll("button.op-nodo")) {
      const es = b.dataset.sec === sec.dataset.sec && (b.dataset.sub || null) === (cual || null);
      b.setAttribute("aria-current", String(es));
      b.tabIndex = es ? 0 : -1;
    }
  }, { passive: true });
  let inicio = "biblioteca";
  try {
    inicio = localStorage.getItem(CLAVE) || inicio;
  } catch {}
  ir(inicio, null, false);
  // Atajo desde fuera (la ruta de señal): abre las Opciones en el apartado de un control y lo señala. El clic no se
  // propaga: así la ruta sigue abierta detrás y, al cerrar, se ve el cambio.
  window.opcionesIrA = (id) => {
    const control = $(id);
    $("btn-opciones").dispatchEvent(new Event("click"));
    ir(control.closest(".op-sec").dataset.sec, control.closest(".op-sub").id, false);
    senalarAjuste(control);
  };
  // Modo Windows (Equalizer APO): su diálogo, en lugar de este.
  $("btn-apo").addEventListener("click", () => {
    dialogo.close();
    if (window.sistemaAbrir) window.sistemaAbrir();
  });

  // ReplayGain (por el volumen del DAC): interruptor y Álbum / Pista. Mientras
  // el diálogo está abierto se refresca el ajuste que se está aplicando.
  let rg = null, rgT = 0;
  const db = (x) => `${x > 0 ? "+" : x < 0 ? "−" : ""}${Math.abs(x).toFixed(1)} dB`;
  function pintarRg(r) {
    rg = r;
    $("rg-activo").checked = r.activo;
    $("rg-fila").hidden = !r.activo;
    $("rg-album").setAttribute("aria-pressed", String(r.modo === "album"));
    $("rg-pista").setAttribute("aria-pressed", String(r.modo === "pista"));
    $("rg-ahora").textContent = r.activo && r.objetivo != null && !r.motivo ? `Ahora ${db(r.objetivo)}` : "";
    $("rg-nota").hidden = !(r.activo && r.motivo);
    $("rg-nota").textContent = r.motivo ? `No se puede aplicar: ${r.motivo}` : "";
  }
  const leerRg = () => invoke("replaygain_obtener").then(pintarRg).catch(() => {});
  const ponerRg = (activo, modo) => invoke("replaygain_definir", { activo, modo }).then(pintarRg).catch((e) => avisar(String(e)));
  $("rg-activo").addEventListener("change", (e) => ponerRg(e.target.checked, rg ? rg.modo : "album"));
  $("rg-album").addEventListener("click", () => ponerRg(true, "album"));
  $("rg-pista").addEventListener("click", () => ponerRg(true, "pista"));
  $("btn-opciones").addEventListener("click", () => {
    leerRg();
    clearInterval(rgT);
    rgT = setInterval(() => (dialogo.open ? leerRg() : clearInterval(rgT)), LECTURA_REPLAYGAIN_MS);
  });

  // Depuración (se recuerda en este equipo): cada casilla pone una clase en
  // el body que muestra su herramienta.
  const leer = (clave) => {
    try {
      return localStorage.getItem(clave) === "1";
    } catch {
      return false;
    }
  };
  function depuracion(id, clave, clase, alApagar) {
    const casilla = $(id);
    const poner = (activo) => {
      if (!activo && alApagar) alApagar();
      document.body.classList.toggle(clase, activo);
      casilla.checked = activo;
    };
    poner(leer(clave));
    casilla.addEventListener("change", () => {
      try {
        localStorage.setItem(clave, casilla.checked ? "1" : "0");
      } catch {}
      poner(casilla.checked);
    });
  }
  // El editor de curvas objetivo («Ecualizar curva…» en el PEQ). Al apagarlo
  // con el editor abierto, se cierra (y la gráfica vuelve a la curva
  // objetivo elegida).
  depuracion("opcion-editor-curvas", "opciones.editor_curvas", "editor-curvas", () => {
    if (!$("peq-editar-curva").hidden) $("peq-editar-cerrar").click();
  });
  // Exportar la medida de auriculares cargada (para squig.link o REW).
  depuracion("opcion-exportar-medida", "opciones.exportar_medida", "exportar-medida");
})();
