// Reproducción aleatoria: la tecla junto a Siguiente pasa por «no», «álbum» (baraja las pistas del álbum o de
// la lista que suena) y «todo» (cualquier pista de la biblioteca). Al reproducir, la pista elegida va primero y el resto
// se baraja; si el modo cambia mientras suena algo, lo que viene detrás se rehace sin cortar la pista en curso.
"use strict";

(() => {
  const MODOS = ["no", "album", "todo"];
  const ROTULO = { no: "Aleatorio", album: "Álbum", todo: "Todo" };
  const TITULO = {
    no: "Aleatorio: no. Clic: barajar el álbum",
    album: "Aleatorio dentro del álbum. Clic: barajar toda la biblioteca",
    todo: "Aleatorio en toda la biblioteca. Clic: apagar el aleatorio",
  };
  let modo = "no";
  try { if (MODOS.includes(localStorage.getItem("acracia.aleatorio"))) modo = localStorage.getItem("acracia.aleatorio"); } catch {}

  // Fisher–Yates
  function barajar(a, desde = 0) {
    for (let i = a.length - 1; i > desde; i--) {
      const j = desde + Math.floor(Math.random() * (i - desde + 1));
      [a[i], a[j]] = [a[j], a[i]];
    }
    return a;
  }
  const todas = () => (typeof pistas !== "undefined" ? pistas.map((p) => p.id) : []);

  // Cola para «reproducir»: `ids` en su orden, `i` la elegida. Con `inicio` (Reproducir sin elegir pista) la primera
  // también sale al azar.
  window.colaAleatoria = (ids, i, inicio = false) => {
    if (modo === "no" || !ids.length) return { ids, indice: i };
    const fuente = modo === "todo" ? todas() : ids;
    if (!fuente.length) return { ids, indice: i };
    // Extraer una aparición, no todas las canciones con ese identificador.
    const pos = inicio ? Math.floor(Math.random() * fuente.length) : modo === "todo" ? fuente.indexOf(ids[i]) : i;
    if (pos < 0 || pos >= fuente.length) return { ids, indice: i };
    const copia = fuente === ids ? ids.slice() : fuente;
    [copia[0], copia[pos]] = [copia[pos], copia[0]];
    return { ids: barajar(copia, 1), indice: 0 };
  };

  // Lo que viene detrás de la pista que suena, según el modo nuevo.
  function siguientes(id) {
    if (modo === "todo") return barajar(todas().filter((x) => x !== id));
    const a = window.albumDePista(id);
    const delAlbum = a ? a.pistas.map((p) => p.id) : [];
    if (modo === "album") return barajar(delAlbum.filter((x) => x !== id));
    return delAlbum.slice(delAlbum.indexOf(id) + 1); // sin aleatorio: el resto del álbum en orden
  }

  function pintar() {
    const b = $("btn-aleatorio");
    b.setAttribute("aria-pressed", String(modo !== "no"));
    b.dataset.modo = modo;
    b.title = TITULO[modo];
    $("lbl-aleatorio").textContent = ROTULO[modo];
  }

  $("btn-aleatorio").addEventListener("click", async () => {
    modo = MODOS[(MODOS.indexOf(modo) + 1) % MODOS.length];
    try { localStorage.setItem("acracia.aleatorio", modo); } catch {}
    pintar();
    avisar(modo === "no" ? "Aleatorio apagado" : modo === "album" ? "Aleatorio: dentro del álbum" : "Aleatorio: toda la biblioteca");
    // sonando algo de la biblioteca: se rehace lo que viene detrás
    const p = estado && estado.reproduccion !== "detenido" && estado.ruta ? pistaPorRuta(estado.ruta) : null;
    if (!p) return;
    const ids = siguientes(p.id);
    try {
      await invoke("cambiar_siguientes", { ids });
    } catch (e) {
      avisar(String(e));
    }
  });
  pintar();
})();
