// Bienvenida: al abrir Acracia sin carpetas de música (la primera vez) pide la carpeta, y en Windows,
// mientras falte Equalizer APO, ofrece instalarlo. Cada paso sale solo si hace falta; la ventana vuelve
// a salir en el siguiente arranque mientras falte alguno.
"use strict";

(() => {
  const ESPERA_APO_MS = 8000;

  const d = document.getElementById("dialogo-bienvenida");
  if (!d) return;
  const $b = (id) => document.getElementById(id);
  const led = (clase, texto) => `<i class="led ${clase}" aria-hidden="true"></i><span class="apo-v">${esc(texto)}</span>`;
  const TEXTO_INSTALAR = Object.freeze({ listo: "Instalar", ocupado: "Instalando…" });
  const TEXTO_CERRAR = Object.freeze({ falta: "Ahora no", listo: "Empezar" });
  // reservas: los textos que puede llegar a tener la tecla, para que no cambie de ancho (textoEstable, app.js)
  const tecla = (id, texto, apagada, reservas = [texto]) =>
    `<button id="${id}" class="mando chico" type="button"${apagada ? " disabled" : ""}><span class="t">${htmlEstable(texto, reservas)}</span></button>`;

  let carpetas = [];
  let apo = null; // estado de Equalizer APO (de sistema_estado), o null si no aplica
  let pasoMusica = false, pasoApo = false;
  let instalado = false;
  const instalando = () => !!(window.apoInstalando && window.apoInstalando());

  function mensaje(texto, mal) {
    const m = $b("bv-msj");
    m.hidden = !texto;
    m.className = "apo-msj " + (mal ? "mal" : "bien");
    m.textContent = texto || "";
  }

  function pintar() {
    $b("bv-musica").hidden = !pasoMusica;
    $b("bv-apo").hidden = !pasoApo;
    const pasos = Number(pasoMusica) + Number(pasoApo);
    $b("bv-intro").textContent = pasos > 1 ? "Antes de empezar, dos cosas:" : "Antes de empezar:";
    if (pasoMusica) {
      $b("bv-v-musica").innerHTML = carpetas.length
        ? led("ok", carpetas[0] + (carpetas.length > 1 ? ` y ${carpetas.length - 1} más` : "")) + tecla("bv-otra", "Añadir otra…")
        : led("mal", "Ninguna") + tecla("bv-elegir", "Elegir carpeta…");
    }
    if (pasoApo) {
      const a = $b("bv-a-apo");
      if (instalado) {
        $b("bv-v-apo").innerHTML = led("ok", "Instalado");
        a.textContent = "Marca tu DAC en la ventana de APO y reinicia Windows.";
      } else {
        $b("bv-v-apo").innerHTML = led("mal", "No instalado") + tecla("bv-instalar", instalando() ? TEXTO_INSTALAR.ocupado : TEXTO_INSTALAR.listo, instalando(), Object.values(TEXTO_INSTALAR));
        a.textContent = instalando()
          ? "Sigue los pasos de su instalador. Windows pedirá permiso."
          : "Hace falta para usar tu EQ fuera de Acracia. Es gratis y libre (GPL). Se descarga de su página oficial.";
      }
    }
    const falta = (pasoMusica && !carpetas.length) || (pasoApo && !instalado);
    textoEstable($b("bv-cerrar").querySelector(".t"), falta ? TEXTO_CERRAR.falta : TEXTO_CERRAR.listo, Object.values(TEXTO_CERRAR));
  }

  async function leerCarpetas() {
    try {
      carpetas = (await invoke("carpetas")) || [];
    } catch (_) {
      carpetas = [];
    }
  }

  async function elegirCarpeta() {
    await agregarCarpeta(); // app.js: elige, guarda y escanea
    await leerCarpetas();
    pintar();
  }

  // La instalación es la de sistema.js: una sola aunque se pulse aquí y en la ventana de APO.
  async function instalarApo() {
    if (instalando() || !window.apoInstalar) return;
    mensaje("Descargando Equalizer APO…", false);
    const enCurso = window.apoInstalar();
    pintar();
    try {
      const a = await enCurso;
      instalado = !!(a && a.instalado);
      mensaje(instalado ? "" : "El instalador se cerró sin terminar.", !instalado);
    } catch (e) {
      mensaje(String(e), true);
    }
    pintar();
  }

  d.addEventListener("click", (e) => {
    if (e.target.closest("#bv-elegir, #bv-otra")) elegirCarpeta();
    if (e.target.closest("#bv-instalar")) instalarApo();
  });
  $b("bv-cerrar").addEventListener("click", () => d.close());
  // Mientras instala no se cierra con Esc (el instalador sigue abierto detrás).
  d.addEventListener("cancel", (e) => { if (instalando()) e.preventDefault(); });

  // Al arrancar: carpetas y el primer estado de APO (lo lee sistema.js al cargar: window.sistemaPrimera).
  const primerApo = Promise.race([window.sistemaPrimera || Promise.resolve(null), new Promise((listo) => setTimeout(() => listo(null), ESPERA_APO_MS))]);
  (async () => {
    await leerCarpetas();
    const v = await primerApo;
    apo = v && v.apo ? v.apo : null;
    pasoMusica = !carpetas.length;
    pasoApo = !!(apo && apo.aplica && !apo.instalado && !apo.simulado);
    if (!pasoMusica && !pasoApo) return;
    pintar();
    if (!d.open) d.showModal();
  })();
})();
