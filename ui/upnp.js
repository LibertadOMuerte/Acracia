// Renderer UPnP/OpenHome: botón de la barra, diálogo para encenderlo y
// apagarlo, nombre, firewall de Windows y lo que suena desde el teléfono.
"use strict";

(function () {

  let vista = null;
  let cortafuegos = null;
  let comprobandoCortafuegos = false;
  let portadaUrl = null;

  // ---------- Botón de la barra ----------
  // En la barra de la pantalla, junto a «F10..Opciones». Su texto se ilumina
  // mientras el renderer está encendido.
  const barra = document.querySelector(".scrtools");
  const boton = document.createElement("button");
  boton.id = "btn-upnp";
  boton.className = "scrbtn txt";
  boton.title = "UPnP/OpenHome: reproduce lo que mandes desde BubbleUPnP, mConnect y otras apps (Qobuz, TIDAL…)";
  boton.innerHTML = '<span class="lb">UPnP</span>';
  const antes = document.getElementById("btn-opciones");
  if (barra) barra.insertBefore(boton, antes && antes.parentNode === barra ? antes : null);

  // ---------- Diálogo ----------
  const d = document.createElement("dialog");
  d.id = "dialogo-upnp";
  d.className = "dialogo upnp";
  d.innerHTML = `
    <h2><i class="ti ti-cast"></i> Renderer UPnP / OpenHome</h2>
    <p class="upnp-explica">Encendido, este PC aparece como reproductor en apps como <b>BubbleUPnP</b> o <b>mConnect</b>.
      Inicia sesión en Qobuz o TIDAL dentro de la app, con tu cuenta, y elige este reproductor: el audio llega
      directamente del servidor a este PC y suena con este motor (bit-perfect o con tu PEQ, en modo exclusivo).
      El teléfono solo hace de mando a distancia.</p>
    <label class="upnp-interruptor"><input id="upnp-activo" type="checkbox"><span class="upnp-pista"></span> <span id="upnp-activo-texto">Apagado</span></label>
    <form id="upnp-form-nombre" class="upnp-nombre">
      <span>Nombre en la red</span>
      <input id="upnp-nombre" type="text" maxlength="60" autocomplete="off" spellcheck="false">
      <button class="boton" type="submit">Guardar</button>
    </form>
    <div id="upnp-estado" class="upnp-estado"></div>
    <div id="upnp-ahora" class="upnp-ahora" hidden></div>
    <div id="upnp-cortafuegos" class="upnp-cortafuegos" hidden>
      <div id="upnp-cortafuegos-texto"></div>
      <label id="upnp-publicas-fila" class="upnp-publicas" hidden><input id="upnp-publicas" type="checkbox"> Permitir también en redes públicas</label>
      <div class="acciones izquierda">
        <button id="upnp-permitir" class="boton">Permitir en el firewall…</button>
        <button id="upnp-comprobar" class="boton">Comprobar otra vez</button>
      </div>
    </div>
    <details class="upnp-ayuda">
      <summary>Cómo usarlo</summary>
      <ol>
        <li>Enciende el renderer. La primera vez, deja pasar al programa en el firewall de Windows (botón de arriba o el aviso de Windows, en redes <b>privadas</b>).</li>
        <li>En el teléfono (misma red Wi-Fi), abre BubbleUPnP o mConnect y elige «<span class="upnp-nombre-ayuda"></span>» como reproductor. Aparece como <b>OpenHome</b> y como UPnP normal: con OpenHome la cola vive en el PC y el teléfono puede bloquearse o salir de casa.</li>
        <li>En la app, entra en Qobuz o TIDAL con tu cuenta y reproduce. Para que no recomprima, en BubbleUPnP desactiva la transcodificación y elige la máxima calidad del servicio.</li>
        <li>El volumen del teléfono mueve el volumen <b>por hardware</b> del DAC si lo tiene (nunca se toca la señal); cada orden sube como mucho 6 dB.</li>
      </ol>
    </details>
    <div class="acciones">
      <button id="upnp-cerrar" class="boton primario">Cerrar</button>
    </div>`;
  document.body.appendChild(d);
  const $u = (id) => document.getElementById(id);

  boton.addEventListener("click", () => {
    pintar();
    d.showModal();
    comprobarCortafuegos();
  });
  $u("upnp-cerrar").addEventListener("click", () => d.close());

  $u("upnp-activo").addEventListener("change", async (ev) => {
    const activo = ev.target.checked;
    ev.target.disabled = true;
    $u("upnp-activo-texto").textContent = activo ? "Encendiendo…" : "Apagando…";
    try {
      vista = await invoke("upnp_definir", { activo, nombre: null });
    } catch (e) {
      aviso(String(e));
    }
    ev.target.disabled = false;
    pintar();
    if (activo) comprobarCortafuegos();
  });

  $u("upnp-form-nombre").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const nombre = $u("upnp-nombre").value.trim();
    try {
      vista = await invoke("upnp_definir", { activo: !!(vista && vista.activo), nombre });
      aviso(vista.encendido ? "Nombre cambiado: las apps lo verán así en unos segundos." : "Nombre guardado.");
    } catch (e) {
      aviso(String(e));
    }
    pintar();
  });

  $u("upnp-permitir").addEventListener("click", async () => {
    const b = $u("upnp-permitir");
    b.disabled = true;
    b.textContent = "Esperando el permiso de Windows…";
    try {
      cortafuegos = await invoke("upnp_permitir_cortafuegos", { publicas: $u("upnp-publicas").checked });
    } catch (e) {
      aviso(String(e));
    }
    b.disabled = false;
    b.textContent = "Permitir en el firewall…";
    pintarCortafuegos();
  });
  $u("upnp-comprobar").addEventListener("click", () => comprobarCortafuegos(true));

  function aviso(t) {
    const a = document.getElementById("aviso-flotante");
    if (!a) return;
    a.textContent = t;
    a.hidden = false;
    clearTimeout(aviso.t);
    aviso.t = setTimeout(() => (a.hidden = true), 5000);
  }

  async function comprobarCortafuegos(forzar) {
    if (comprobandoCortafuegos || (cortafuegos && !forzar)) {
      pintarCortafuegos();
      return;
    }
    comprobandoCortafuegos = true;
    pintarCortafuegos();
    try {
      cortafuegos = await invoke("upnp_cortafuegos");
    } catch (e) {
      cortafuegos = { aplica: true, ok: false, detalle: String(e), permitidos: [], bloqueados: [], redes: [] };
    }
    comprobandoCortafuegos = false;
    pintarCortafuegos();
  }

  const NOMBRE_RED = { Private: "privada", Public: "pública", DomainAuthenticated: "de dominio" };

  function pintarCortafuegos() {
    const caja = $u("upnp-cortafuegos");
    if (cortafuegos && !cortafuegos.aplica) {
      caja.hidden = true;
      return;
    }
    caja.hidden = false;
    const t = $u("upnp-cortafuegos-texto");
    if (comprobandoCortafuegos) {
      t.innerHTML = '<i class="ti ti-shield"></i> Comprobando el firewall de Windows…';
      return;
    }
    if (!cortafuegos) {
      t.textContent = "";
      return;
    }
    const redes = cortafuegos.redes.map((r) => `${esc(r.nombre || r.interfaz)} (red ${NOMBRE_RED[r.categoria] || esc(r.categoria)})`).join(", ");
    const publica = cortafuegos.redes.some((r) => r.categoria === "Public");
    $u("upnp-publicas-fila").hidden = !publica;
    let html;
    if (cortafuegos.detalle) {
      html = `<i class="ti ti-shield-question"></i> ${esc(cortafuegos.detalle)}`;
    } else if (cortafuegos.ok) {
      html = `<i class="ti ti-shield-check ok"></i> Firewall de Windows: permitido${redes ? " en " + redes : ""}.`;
    } else {
      const bloqueo = cortafuegos.bloqueados.length ? ` Una regla lo <b>bloquea</b> (${esc(cortafuegos.bloqueados.join(", "))}), quizá por cancelar el aviso de Windows.` : "";
      html = `<i class="ti ti-shield-x mal"></i> Firewall de Windows: sin paso en ${redes || "esta red"}. Las apps no verán el reproductor.${bloqueo}`;
      if (publica) html += ` <span class="tenue">Tu red es <b>pública</b>: cámbiala a privada (Configuración → Red e Internet) o permite también las públicas.</span>`;
    }
    t.innerHTML = html;
    $u("upnp-permitir").hidden = !!cortafuegos.ok;
  }

  function pintar() {
    const v = vista;
    boton.classList.toggle("activo", !!(v && v.encendido));
    if (!d.open || !v) return;
    const chk = $u("upnp-activo");
    if (!chk.disabled) chk.checked = v.activo;
    $u("upnp-activo-texto").textContent = v.ocupado ? "…" : v.encendido ? "Encendido" : v.activo && v.error ? "No se pudo encender" : "Apagado";
    const nombre = $u("upnp-nombre");
    if (document.activeElement !== nombre) nombre.value = v.nombre;
    nombre.placeholder = v.nombre_predeterminado;
    d.querySelectorAll(".upnp-nombre-ayuda").forEach((e) => (e.textContent = v.nombre));
    const est = $u("upnp-estado");
    if (v.error) {
      est.className = "upnp-estado error";
      est.textContent = v.error;
    } else if (v.encendido) {
      est.className = "upnp-estado";
      const dirs = v.direcciones.length ? v.direcciones.join(", ") : "sin red";
      est.innerHTML = `<i class="ti ti-broadcast ok"></i> Visible en la red como «${esc(v.nombre)}» · ${esc(dirs)}`;
    } else {
      est.className = "upnp-estado tenue";
      est.textContent = "Apagado: no aparece en la red.";
    }
    const r = v.renderer;
    const ahora = $u("upnp-ahora");
    ahora.hidden = !(r && (r.controlando || r.error));
    if (!ahora.hidden) {
      const quien = r.cliente ? ` desde ${esc(r.cliente)}` : "";
      let txt = `<i class="ti ti-device-mobile"></i> ${esc(r.modo)}${quien}: `;
      if (r.titulo) txt += `<b>${esc(r.titulo)}</b>${r.artista ? " · " + esc(r.artista) : ""}`;
      if (r.cargando) {
        const pct = r.total ? ` ${Math.round((100 * r.descargado) / r.total)} %` : "";
        txt += ` <span class="tenue">(cargando${pct})</span>`;
      }
      if (r.error) txt += `<div class="error">${esc(r.error)}</div>`;
      ahora.innerHTML = txt;
    }
  }

  async function sondearUpnp() {
    try {
      vista = await invoke("upnp_estado");
      pintar();
    } catch (e) {
      console.error(e);
    }
    setTimeout(sondearUpnp, !window.ventanaVisible() ? 5000 : vista && vista.encendido ? 1000 : 3000);
  }
  sondearUpnp();

  // ---------- Lo que suena por el renderer, para app.js ----------

  // Título y artista si lo que suena en el motor es una pista del renderer.
  window.upnpPista = function (e) {
    const r = vista && vista.renderer;
    if (!r || !e || !e.ruta || r.ruta !== e.ruta || e.reproduccion === "detenido") return null;
    const partes = [r.artista, r.album].filter(Boolean);
    return { titulo: r.titulo || "Pista de UPnP", artista: partes.join(" — ") || (r.cliente ? `UPnP · ${r.cliente}` : "UPnP") };
  };

  window.upnpPortada = async function (img) {
    const url = vista && vista.renderer && vista.renderer.portada;
    if (url === portadaUrl) return;
    portadaUrl = url;
    img.removeAttribute("src");
    if (!url) return;
    const datos = await invoke("upnp_portada", { url });
    if (portadaUrl === url && datos) img.src = datos;
  };
  window.upnpOlvidarPortada = function () {
    portadaUrl = null;
  };
})();
