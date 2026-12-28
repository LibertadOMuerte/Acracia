// Interruptor EXCLUSIVO / SISTEMA (§6): la EQ en el reproductor (modo
// exclusivo, bit-perfect sin EQ) o la misma EQ para todo Windows con
// Equalizer APO. Botones en la barra y diálogo con el estado de APO.
"use strict";

(function () {
  const SONDEO_APO_MS = 3000;
  const CAMBIO_DISPOSITIVO_MS = 400;
  const TOLERANCIA_DB = 0.01;
  const PRECISION_VISIBLE_DB = 0.001; // por debajo se muestra «< 0,001 dB»
  const DECIMALES_PRECISION = 3;
  const TEXTO_INSTALAR = Object.freeze({ listo: "Instalar…", ocupado: "Instalando…" });

  const db = (v) => (v > 0 ? "+" : v < 0 ? "−" : "") + Math.abs(v).toFixed(1) + " dB";
  const fsTexto = (f) => (f / HZ_POR_KHZ).toFixed(f % HZ_POR_KHZ ? 1 : 0) + " kHz";

  let vista = null;
  // El primer estado leído (la Bienvenida lo espera para saber si falta Equalizer APO).
  let primeraVista;
  window.sistemaPrimera = new Promise((listo) => (primeraVista = listo));
  let ocupado = false;
  let sondeo = null;

  // ---------- Selector «Aplicar la EQ a» de la barra de reproducción ----------
  // Está en index.html (#modo-eq): «Esta app» (exclusivo) y «Windows» (sistema). En el ecualizador sale en la
  // barra de reproducción reducida, en una fila (estilo.css «barra reducida del ecualizador»).
  const grupo = document.getElementById("modo-eq");
  document.querySelectorAll("#modo-eq [data-modo]").forEach((b) =>
    b.addEventListener("click", () => {
      if (vista && b.dataset.modo === vista.modo) return;
      cambiar({ modo: b.dataset.modo });
    }),
  );

  // ---------- Aviso en el PEQ ----------
  const peq = document.getElementById("peq");
  const nota = document.createElement("div");
  nota.className = "sistema-nota";
  nota.hidden = true;
  if (peq) {
    const cab = peq.querySelector(".peq-cabecera");
    peq.insertBefore(nota, cab ? cab.nextSibling : peq.firstChild);
  }
  // El aviso del modo SISTEMA solo sale la primera vez: al pulsar Aceptar o
  // al salir del PEQ con él a la vista queda como visto. Los errores salen siempre.
  const CLAVE_VISTO = "hifi-aviso-sistema-visto";
  let avisoVisto = false;
  try { avisoVisto = localStorage.getItem(CLAVE_VISTO) === "1"; } catch (_) { /* sin almacenamiento */ }
  const marcarVisto = () => {
    avisoVisto = true;
    try { localStorage.setItem(CLAVE_VISTO, "1"); } catch (_) { /* sin almacenamiento */ }
  };
  nota.addEventListener("click", (e) => {
    if (e.target.closest("[data-abrir]")) abrir();
    if (e.target.closest("[data-aceptar]")) {
      marcarVisto();
      nota.hidden = true;
    }
  });
  if (peq) {
    new MutationObserver(() => {
      if (peq.hidden && !nota.hidden && !nota.classList.contains("error")) {
        marcarVisto();
        nota.hidden = true;
      }
    }).observe(peq, { attributes: true, attributeFilter: ["hidden"] });
  }

  // ---------- Diálogo ----------
  const d = document.createElement("dialog");
  d.id = "dialogo-sistema";
  // Menú con banda, como Opciones: estado, uso y precisión en filas rotuladas (nombre · valor · ayuda corta).
  d.className = "dialogo opciones apo";
  d.setAttribute("aria-label", "Equalizer APO");
  d.innerHTML = `
    <div class="banda" aria-hidden="true">Equalizer APO</div>
    <div class="op-panel apo-panel">
      <p class="apo-intro">Pone tu EQ en todo Windows, no solo en Acracia.</p>
      <p id="sistema-aviso" class="apo-msj" hidden></p>
      <div class="op-sub">
        <h4>Estado</h4>
        <div class="op-fila"><span class="op-et">Equalizer APO</span><span class="op-ctl" id="apo-v-estado"></span><span class="op-ayuda" id="apo-a-estado"></span></div>
        <div class="op-fila" id="apo-f-dac"><span class="op-et">Salida</span><span class="op-ctl" id="apo-v-dac"></span><span class="op-ayuda" id="apo-a-dac"></span></div>
      </div>
      <div class="op-sub" id="apo-s-uso">
        <h4>Uso</h4>
        <div class="op-fila"><span class="op-et">Aplicar la EQ a</span>
          <span class="op-ctl"><span class="band op-seg sistema-modo" role="group" aria-label="Aplicar la EQ a"><button class="seg" type="button" data-modo="exclusivo">Esta app</button><button class="seg" type="button" data-modo="sistema">Todo Windows</button></span></span>
          <span class="op-ayuda" id="apo-a-modo"></span></div>
        <label class="op-fila" id="apo-f-extremo"><span class="op-et">Salida de Windows</span>
          <span class="lcdsel"><span class="tx"><select id="sistema-extremo"></select></span><span class="k" aria-hidden="true">▾</span></span>
          <span class="op-ayuda">Dónde pone APO tu EQ.</span></label>
        <label class="op-fila op-chk"><input id="sistema-siempre" type="checkbox" class="onoff pulsable"><span class="op-et">EQ siempre en Windows</span>
          <span class="op-ayuda">También mientras usas esta app. Así Windows nunca suena de golpe más fuerte.</span></label>
        <label class="op-fila op-chk" id="apo-f-apagar"><input id="sistema-apagar" type="checkbox" class="onoff pulsable"><span class="op-et">Apagar tus otras órdenes</span>
          <span class="op-ayuda" id="apo-a-apagar"></span></label>
      </div>
      <div class="op-sub" id="apo-s-precision">
        <h4>Precisión</h4>
        <div class="op-fila"><span class="op-et">Diferencia</span><span class="op-ctl" id="apo-v-prec"></span>
          <span class="op-ayuda">Entre la EQ de APO y la de esta app.</span></div>
      </div>
    </div>
    <div class="op-pie apo-pie">
      <button id="sistema-carpeta" class="mando chico" type="button" title="Abre la carpeta de configuración de APO"><span class="t">Abrir carpeta</span></button>
      <button id="sistema-permiso" class="mando chico" type="button" hidden title="Permite escribir en la carpeta de APO (pide administrador una vez)"><span class="t">Dar permiso…</span></button>
      <button id="sistema-quitar" class="mando chico" type="button" title="Vuelve a esta app y borra de APO todo lo de Acracia"><span class="t">Quitar de APO</span></button>
      <span class="grow"></span>
      <button id="sistema-cerrar" class="mando chico" type="button"><span class="t">Cerrar</span><kbd>Esc</kbd></button>
    </div>`;
  document.body.appendChild(d);

  // Pasar de Windows (todo el sistema) a exclusivo (esta app): el volumen de
  // Windows deja de aplicarse y puede sonar de golpe mucho más fuerte. (Al
  // pasar a Windows no se avisa.)
  const dv = document.createElement("dialog");
  dv.id = "dialogo-sistema-volumen";
  dv.className = "dialogo volumen";
  dv.setAttribute("aria-label", "Cuidado con el volumen");
  dv.innerHTML = `
    <div class="banda" aria-hidden="true">Volumen</div>
    <div class="items">
      <p class="volumen-consejo">Baja el volumen antes de continuar para proteger tus oídos y los drivers.</p>
      <p class="volumen-nota">En esta app no se aplica el volumen de Windows: puede sonar mucho más fuerte.</p>
      <div class="acciones">
        <button id="sistema-volumen-cancelar" class="mando" autofocus><span class="t">Cancelar</span><kbd>Esc</kbd></button>
        <button id="sistema-volumen-seguir" class="mando"><span class="t">Pasar a esta app</span></button>
      </div>
    </div>`;
  document.body.appendChild(dv);
  function confirmarVolumen() {
    return new Promise((resolver) => {
      const fin = (ok) => {
        dv.close();
        resolver(ok);
      };
      document.getElementById("sistema-volumen-seguir").onclick = () => fin(true);
      document.getElementById("sistema-volumen-cancelar").onclick = () => fin(false);
      dv.oncancel = () => resolver(false);
      dv.showModal();
    });
  }

  const $s = (id) => document.getElementById(id);

  d.querySelectorAll(".sistema-modo [data-modo]").forEach((b) =>
    b.addEventListener("click", () => {
      if (vista && b.dataset.modo === vista.modo) return;
      cambiar({ modo: b.dataset.modo });
    }),
  );
  $s("sistema-cerrar").addEventListener("click", () => d.close());
  d.addEventListener("close", () => {
    clearInterval(sondeo);
    sondeo = null;
  });
  $s("sistema-extremo").addEventListener("change", (e) => cambiar({ extremo: e.target.value }));
  d.addEventListener("change", (e) => {
    if (e.target.id === "sistema-apagar") cambiar({ apagarResto: e.target.checked });
    if (e.target.id === "sistema-siempre") cambiar({ siempre: e.target.checked });
  });
  d.addEventListener("click", (e) => {
    if (e.target.closest("#sistema-selector")) accion("selector");
    if (e.target.closest("#sistema-instalar")) instalarDesdeAqui();
  });
  $s("sistema-carpeta").addEventListener("click", () => accion("carpeta"));
  $s("sistema-permiso").addEventListener("click", async () => {
    await accion("permiso");
    if (vista && vista.modo !== "sistema") cambiar({ modo: "sistema" });
  });
  $s("sistema-quitar").addEventListener("click", async () => {
    // Quitar de APO también vuelve a exclusivo.
    if (ocupado || (vista && vista.modo === "sistema" && !(await confirmarVolumen()))) return;
    ocupado = true;
    pintar();
    try {
      vista = await invoke("sistema_quitar");
      mensaje("Quitado de APO. Tu EQ suena solo en esta app.", false);
    } catch (e) {
      mensaje(String(e), true);
    }
    ocupado = false;
    pintar();
  });

  async function abrir() {
    if (!d.open) d.showModal();
    await refrescar();
    clearInterval(sondeo);
    // Mientras está abierto: lo que escribe en segundo plano y los cambios
    // hechos en el Device Selector.
    sondeo = setInterval(refrescar, SONDEO_APO_MS);
  }

  // Instalar Equalizer APO: se descarga el instalador oficial y se abre (pide administrador).
  // Una sola instalación a la vez: la Bienvenida usa la misma (window.apoInstalar) y las
  // dos ventanas ven que está en marcha. Devuelve el estado de APO al cerrarse el instalador.
  let instalacion = null;
  const instalando = () => instalacion !== null;
  function instalarApo() {
    if (!instalacion) {
      instalacion = invoke("apo_instalar").finally(() => {
        instalacion = null;
        refrescar();
      });
      pintar();
    }
    return instalacion;
  }
  window.apoInstalar = instalarApo;
  window.apoInstalando = instalando;

  async function instalarDesdeAqui() {
    if (instalando()) return;
    mensaje("Descargando Equalizer APO… Luego sigue los pasos de su instalador.", false);
    try {
      const a = await instalarApo();
      mensaje(a && a.instalado ? "Instalado. Marca tu DAC en la ventana de APO y reinicia Windows." : "El instalador se cerró sin terminar.", !(a && a.instalado));
    } catch (e) {
      mensaje(String(e), true);
    }
  }

  async function accion(que) {
    try {
      await invoke("sistema_abrir", { que });
      if (que === "selector") mensaje("Marca tu DAC y reinicia Windows. Luego elige «Todo Windows».", false);
    } catch (e) {
      mensaje(String(e), true);
    }
    refrescar();
  }

  let mensajeFijo = null;
  function mensaje(texto, error) {
    mensajeFijo = { texto, error };
    pintar();
  }

  async function cambiar({ modo, apagarResto, extremo, siempre }) {
    if (ocupado) return;
    if (modo === "exclusivo" && vista && vista.modo === "sistema" && !(await confirmarVolumen())) return;
    ocupado = true;
    mensajeFijo = null;
    pintar();
    try {
      vista = await invoke("sistema_definir", {
        modo: modo ?? null,
        apagarResto: apagarResto ?? null,
        extremo: extremo ?? null,
        siempre: siempre ?? null,
      });
      if (modo === "sistema") mensajeFijo = null;
    } catch (e) {
      // No se pudo: se explica en el diálogo.
      mensajeFijo = { texto: String(e), error: true };
      if (!d.open) abrir();
      try {
        vista = await invoke("sistema_estado");
      } catch (_) {}
    }
    ocupado = false;
    pintar();
    if (window.cargarVolumen) window.cargarVolumen();
  }

  async function refrescar() {
    try {
      vista = await invoke("sistema_estado");
    } catch (e) {
      vista = null;
      mensajeFijo = { texto: String(e), error: true };
    }
    pintar();
    primeraVista(vista);
  }

  // ---------- Pintar ----------
  function pintar() {
    const modo = vista ? vista.modo : "exclusivo";
    document.body.classList.toggle("modo-sistema", modo === "sistema");
    for (const cont of [grupo, d.querySelector(".sistema-modo")]) {
      if (!cont) continue;
      cont.querySelectorAll("[data-modo]").forEach((b) => {
        b.classList.toggle("activo", b.dataset.modo === modo);
        b.disabled = ocupado;
        b.setAttribute("aria-pressed", b.dataset.modo === modo ? "true" : "false");
      });
    }
    grupo.classList.toggle("ocupado", ocupado || !!(vista && vista.ocupado));
    const problema = vista && vista.modo === "sistema" && vista.escritura && vista.escritura.error;
    grupo.classList.toggle("problema", !!problema);
    pintarNota();
    if (window.bandejaInformar) window.bandejaInformar();
    if (vista && vista.aviso) mensajeFijo = { texto: vista.aviso, error: true };
    if (!d.isConnected) return;
    pintarDialogo();
  }

  function pintarNota() {
    if (!vista || vista.modo !== "sistema") {
      nota.hidden = true;
      return;
    }
    const salida = vista.destino ? vista.destino.nombre : "Windows";
    const err = vista.escritura && vista.escritura.error;
    // Ya visto (y sin error): no se repite. Si ya está a la vista, se queda hasta Aceptar.
    if (!err && avisoVisto && nota.hidden) return;
    if (!err && nota.hidden) marcarVisto();
    nota.hidden = false;
    nota.classList.toggle("error", !!err);
    // Cuadro de mensaje de Windows 98: icono, título, líneas cortas y botones abajo a la derecha.
    const icono = err
      ? `<svg class="sn-ico" viewBox="0 0 16 16" aria-hidden="true"><path class="f" d="M7 1h2v1h1v2h1v2h1v2h1v2h1v2h1v3H1v-3h1v-2h1V8h1V6h1V4h1V2h1z"/><path class="g" d="M7 5h2v5H7zM7 11h2v2H7z"/></svg>`
      : `<svg class="sn-ico" viewBox="0 0 16 16" aria-hidden="true"><path class="f" d="M5 1h6v1h2v1h1v2h1v6h-1v2h-1v1h-2v1H5v-1H3v-1H2v-2H1V5h1V3h1V2h2z"/><path class="g" d="M7 3h2v2H7zM6 6h3v6h1v1H6v-1h1V7H6z"/></svg>`;
    const fs = vista.destino && vista.destino.frecuencia ? ` a <span class="sn-v">${esc(fsTexto(vista.destino.frecuencia))}</span>` : "";
    nota.innerHTML = err
      ? `${icono}<div class="sn-cuerpo"><p class="sn-ttl">No se pudo escribir la EQ para Equalizer APO</p><p>${esc(err)}</p></div>` +
        `<div class="sn-botones"><button class="sn-b" data-abrir>Ver…</button></div>`
      : `${icono}<div class="sn-cuerpo"><p class="sn-ttl">Modo SISTEMA</p>` +
        `<p>Equalizer APO aplica esta EQ a todo lo que suena por <span class="sn-v">${esc(salida)}</span>${fs}, con preamp <span class="sn-v">${esc(db(vista.preamp_db))}</span>.</p>` +
        `<p>Tus cambios se aplican al momento.</p>` +
        `<p class="sn-nota">La comparación A/B solo funciona en exclusivo.</p></div>` +
        `<div class="sn-botones"><button class="sn-b" data-aceptar>Aceptar</button><button class="sn-b" data-abrir>Detalles…</button></div>`;
  }

  // Un valor con su piloto: ok (verde), mal (rojo) o aviso (amarillo).
  const led = (clase, texto) => `<i class="led ${clase}" aria-hidden="true"></i><span class="apo-v">${esc(texto)}</span>`;
  // reservas: los textos que puede llegar a tener la tecla, para que no cambie de ancho (textoEstable, app.js)
  const tecla = (id, texto, titulo, reservas = [texto]) =>
    `<button id="${id}" class="mando chico" type="button" title="${esc(titulo)}"${ocupado || instalando() ? " disabled" : ""}><span class="t">${htmlEstable(texto, reservas)}</span></button>`;

  function pintarDialogo() {
    const v = vista;
    const aviso = $s("sistema-aviso");
    aviso.hidden = !mensajeFijo;
    if (mensajeFijo) {
      aviso.className = "apo-msj " + (mensajeFijo.error ? "mal" : "bien");
      aviso.textContent = mensajeFijo.texto;
    }
    const a = v ? v.apo : { aplica: false, instalado: false, extremos: [] };
    const listo = !!(v && a.aplica && a.instalado);

    // Estado: APO y la salida
    const vEst = $s("apo-v-estado"), aEst = $s("apo-a-estado");
    aEst.className = "op-ayuda";
    if (!v || !a.aplica) {
      vEst.innerHTML = led("mal", "Solo en Windows");
      aEst.textContent = "";
    } else if (!a.instalado) {
      vEst.innerHTML = led("mal", "No instalado") + tecla("sistema-instalar", instalando() ? TEXTO_INSTALAR.ocupado : TEXTO_INSTALAR.listo, "Descarga el instalador oficial y lo abre", Object.values(TEXTO_INSTALAR));
      aEst.textContent = "Gratis y libre (GPL). Se descarga de su página oficial.";
    } else {
      vEst.innerHTML = led("ok", `Instalado${a.version ? " · " + a.version : ""}${a.simulado ? " (simulado)" : ""}`);
      aEst.textContent = a.detalle || "";
      aEst.classList.toggle("mal", !!a.detalle);
    }
    const dst = v && v.destino;
    $s("apo-f-dac").hidden = !listo;
    if (listo) {
      const vDac = $s("apo-v-dac"), aDac = $s("apo-a-dac");
      aDac.className = "op-ayuda";
      if (!dst) {
        vDac.innerHTML = led("aviso", "Ninguna") + tecla("sistema-selector", "Elegir salidas…", "Abre el Device Selector de APO (pide administrador)");
        aDac.textContent = "";
      } else {
        const ok = dst.con_apo && !dst.mejoras_desactivadas;
        vDac.innerHTML = led(ok ? "ok" : "mal", dst.nombre + (dst.frecuencia ? " · " + fsTexto(dst.frecuencia) : "")) +
          (a.simulado ? "" : tecla("sistema-selector", "Elegir salidas…", "Abre el Device Selector de APO (pide administrador)"));
        aDac.textContent = !dst.con_apo
          ? "APO no está en esta salida. Márcala en «Elegir salidas…» y reinicia Windows."
          : dst.mejoras_desactivadas
            ? "Windows tiene las mejoras desactivadas aquí: APO no se carga."
            : "";
        aDac.classList.toggle("mal", !ok);
      }
    }

    // Uso
    $s("apo-s-uso").hidden = !listo;
    if (listo) {
      const aModo = $s("apo-a-modo");
      aModo.className = "op-ayuda";
      if (v.modo === "sistema") aModo.textContent = "APO aplica tu EQ a todo lo que suena. Esta app suena sin la suya.";
      else if (v.motivo) {
        aModo.textContent = `Todo Windows no está disponible: ${v.motivo}`;
        aModo.classList.add("mal");
      } else aModo.textContent = v.siempre && v.en_windows ? "Tu EQ suena aquí y en el resto de Windows." : "Tu EQ suena solo en esta app.";
      const sel = $s("sistema-extremo");
      const auto = v.destino && !v.extremo ? `Automática · ${v.destino.nombre}` : "Automática";
      const opciones = [`<option value="">${esc(auto)}</option>`].concat(
        a.extremos.map((e) => `<option value="${esc(e.id)}">${esc(e.nombre)}${e.con_apo ? "" : " · sin APO"}</option>`),
      );
      const html2 = opciones.join("");
      if (sel.dataset.html !== html2) {
        sel.innerHTML = html2;
        sel.dataset.html = html2;
      }
      sel.value = v.extremo || "";
      sel.disabled = ocupado;
      const siempre = $s("sistema-siempre");
      siempre.checked = v.siempre;
      siempre.disabled = ocupado;
      const p = v.propias;
      const hay = !!(p && (p.activas.length || p.apagadas.length));
      $s("apo-f-apagar").hidden = !hay;
      if (hay) {
        const apagar = $s("sistema-apagar");
        apagar.checked = v.apagar_resto;
        apagar.disabled = ocupado;
        const aAp = $s("apo-a-apagar");
        aAp.className = "op-ayuda";
        let t = "Las de tu config.txt, mientras tu EQ esté en Windows.";
        if (p.apagadas.length) t += ` Apagadas: ${p.apagadas.length}.`;
        if (p.activas.length && v.modo === "sistema") {
          t += ` ${p.activas.length} siguen activas y se suman a tu EQ.`;
          aAp.classList.add("mal");
        }
        aAp.textContent = t;
      }
    }

    // Precisión: lo que más se aparta el FIR que lee APO, a las frecuencias calculadas
    const errs = listo && v.precision ? v.precision.map((x) => x.fir_db).filter((x) => x != null) : [];
    $s("apo-s-precision").hidden = !errs.length;
    if (errs.length) {
      const peor = Math.max(...errs);
      $s("apo-v-prec").innerHTML = led(peor < TOLERANCIA_DB ? "ok" : "aviso", peor < PRECISION_VISIBLE_DB ? `< ${String(PRECISION_VISIBLE_DB).replace(".", ",")} dB` : `${peor.toFixed(DECIMALES_PRECISION).replace(".", ",")} dB`);
    }

    // Lo último que se escribió para APO: solo si falló
    const e = v && v.escritura;
    if (e && e.error && !mensajeFijo) {
      aviso.hidden = false;
      aviso.className = "apo-msj mal";
      aviso.textContent = e.error;
    }

    const err = (e && e.error) || (mensajeFijo && mensajeFijo.error && mensajeFijo.texto) || "";
    const p = v && v.propias;
    $s("sistema-permiso").hidden = !/permiso/i.test(err);
    $s("sistema-carpeta").hidden = !listo;
    $s("sistema-quitar").hidden = !listo || !(p && (p.bloque || p.apagadas.length));
    d.querySelectorAll(".apo-pie button").forEach((b) => (b.disabled = ocupado && b.id !== "sistema-cerrar"));
  }

  // El selector de salida: en modo sistema puede cambiar a qué salida va la EQ.
  const selDisp = document.getElementById("dispositivo");
  if (selDisp) selDisp.addEventListener("change", () => setTimeout(refrescar, CAMBIO_DISPOSITIVO_MS));

  window.sistemaRefrescar = refrescar;
  window.sistemaModo = () => (vista ? vista.modo : "exclusivo");
  window.sistemaCambiar = (modo) => (vista && vista.modo === modo ? Promise.resolve() : cambiar({ modo }));
  // «Equalizer APO…» en Opciones.
  window.sistemaAbrir = abrir;
  refrescar();
})();
