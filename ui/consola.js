// Consola del reproductor: la pantalla (reproducción con el disco y el kaiju,
// biblioteca de álbumes o PEQ), la barra de reproducción (teclas, ruta de
// señal, formato, recorrido de la pista) y los atajos F2..F10.
// Los datos los sigue trayendo app.js (sondear, dibujarTabla); aquí se
// pintan y se convierten en órdenes para el motor.
"use strict";

(() => {
  // Rejilla de álbumes: filas con botones fuera de la vista y margen para encender el desvanecido de los bordes.
  const FILAS_EXTRA = 2;
  const UMBRAL_BORDE_PX = 2;
  // Portadas (las carga portadas.js): cuánto precarga la rejilla y cuánto se espera al abrir un álbum.
  const PANTALLAS_PRECARGA_DELANTE = 3; // en el sentido en que se desplazaba
  const PANTALLAS_PRECARGA_DETRAS = 1;
  const QUIETUD_MS = 150;               // sin desplazarse este tiempo, se precarga
  const FILAS_CORTADAS = 1;             // la fila que asoma por abajo también cuenta como vista
  const ESPERA_PORTADA_MS = 500;
  // Posición de la rejilla que se recuerda (al volver de un álbum, al reabrir el programa, al cambiar el tamaño).
  const GUARDA_AJUSTE_MS = 150;         // un desplazamiento hecho por el programa no cambia el disco de referencia
  const GUARDAR_POSICION_MS = 500;      // se guarda en disco tras este rato sin desplazarse
  const FRACCION_VISIBLE_MIN = 0.5;     // al encoger la ventana, el disco de referencia sigue al menos así de visible
  // Con canciones debajo, la portada de la rejilla no encoge de LADO_DISCO_MIN_EM mientras los discos no pasen de
  // FRACCION_DISCOS_MAX del visor; en ventanas muy bajas sí, hasta LADO_DISCO_SUELO_EM.
  const LADO_DISCO_MIN_EM = 9;
  const LADO_DISCO_SUELO_EM = 5;
  const FRACCION_DISCOS_MAX = 0.65;
  // «Otros discos» del artista junto a las pistas, y los artistas que no cuentan como tales.
  // La portada del disco bajo el artista y en grande: margen de la grande hasta el borde de la ventana.
  const PORTADA_GRANDE_MARGEN = 0.86;   // fracción de la ventana que puede ocupar
  const SIN_ARTISTA = /^(|artista desconocido|varios artistas|various artists|va)$/i;
  // Si no caben todos, el primero que no cabe asoma esta parte de su alto (se ve que hay más y que se puede bajar).
  const OTROS_ASOMA = 0.4;
  const OTROS_HUECO_MIN_PX = 2;         // para que asome, el aire entre discos puede encogerse hasta aquí

  // Respuesta de los controles y ritmo de dibujo.
  const ANTICIPO_MEDICION_MS = 120;
  const DURACION_FANTASMA_MS = 1200;
  const CUADRO_MS = Object.freeze({ normal: 40, reposo: 115, reducido: 250, esperaReducida: 240 });

  const NIVELES_MS = 60;
  const ILUMINACION_MS = 140;

  // Hash de enteros (ruido y variaciones por celda) y de texto (FNV-1a de 32 bits).
  const HASH = Object.freeze({ PRIMO_X: 374761393, PRIMO_Y: 668265263, PRIMO_SEMILLA: 2147483647, MEZCLA: 1274126177, DESPLAZA_1: 13, DESPLAZA_2: 16 });
  const FNV_BASE = 2166136261, FNV_PRIMO = 16777619;
  const MASCARA_16_BITS = 0xffff;
  const VUELTA = Math.PI * 2;                 // un arco de una vuelta entera
  const SVG_NS = "http://www.w3.org/2000/svg";
  const GRADOS_VUELTA = 360;
  const NUMERO_SIN_NUMERO = 1e9;              // las pistas sin número van detrás de todas
  // Menús que salen de la barra
  const POP_MARGEN_TECHO_PX = 6;              // no llegan a tocar la barra de arriba
  const POP_ALTO_MIN_PX = 96;

  // ---------------------------------------------------------------- portada
  // Sin carátula: una trama de 8×8 del color del álbum, a cuadros de 1/32 del lado.
  const TESELAS = [[0xAA,0x55,0xAA,0x55,0xAA,0x55,0xAA,0x55],[0xCC,0xCC,0x33,0x33,0xCC,0xCC,0x33,0x33],[0xFF,0,0xFF,0,0xFF,0,0xFF,0],
    [0xFF,0xFF,0,0,0xFF,0xFF,0,0],[0xAA,0xAA,0xAA,0xAA,0xAA,0xAA,0xAA,0xAA],[0x88,0x44,0x22,0x11,0x88,0x44,0x22,0x11],
    [0x11,0x22,0x44,0x88,0x11,0x22,0x44,0x88],[0xCC,0x66,0x33,0x99,0xCC,0x66,0x33,0x99],[0x88,0,0x22,0,0x88,0,0x22,0],
    [0xFF,0xAA,0xFF,0xAA,0xFF,0xAA,0xFF,0xAA],[0xFF,0x88,0x88,0x88,0xFF,0x88,0x88,0x88],[0xF0,0xF0,0xF0,0xF0,0x0F,0x0F,0x0F,0x0F]];
  const LADO_TESELA = 8;
  const TRAMA_CUADROS_POR_LADO = 32;
  const TRAMA_SATURACION = 35, TRAMA_LUZ = 32;   // %
  // La carátula impresa en el disco: su luminosidad (Rec. 601) a 256×256, con los niveles estirados del 2 % al 98 %.
  const LUMINANCIA_LADO_PX = 256;
  const LUMINANCIA_PESO = Object.freeze({ r: 0.299, g: 0.587, b: 0.114 });
  const NIVEL_BAJO = 0.02, NIVEL_ALTO = 0.98, RANGO_NIVELES_MIN = 24;

  // ---------------------------------------------------------------- escena: disco y kaiju
  // La escena mide 583 × 448 (.artscale en estilo.css) y se escala a su caja; el disco ocupa su cuadrado izquierdo.
  const ESCENA_PX = Object.freeze({ ancho: 583, alto: 448 });
  const DISCO_DISENO_PX = 896;                // el lienzo del disco (index.html): los tamaños fijos se escalan desde aquí
  // Letra del kaiju (estilo.css: cada carácter 12 px de ancho y 23 px de línea); el dibujo ocupa 27 columnas.
  const LETRA_KAIJU_PX = Object.freeze({ ancho: 12, alto: 23 }), COLUMNAS_KAIJU = 27;
  const MARGEN_KAIJU_PX = Object.freeze({ derecha: 2, abajo: 4 });
  // disco centrado en su cuadrado (la parte izquierda de la caja) y más grande; el kaiju va a su derecha
  const DC = [0.5, 0.5], DR = 0.465;
  // El álbum elegido de la rejilla: cuatro esquinas de caracteres de MS-DOS (estilo.css, .alb .tapa i)
  const ESQUINAS = [..."╔╗╚╝"].map((c) => `<i>${c}</i>`).join("");
  // La A del anarquismo del botón «Acracia», que también va en el disco; en radios de su círculo
  const A_ANARQUIA = new Path2D(document.querySelector("#btn-banda .a-anarquia path").getAttribute("d"));
  // Kaiju: arte ASCII original de Ooyamaneko, usado tal cual a petición del
  // autor de la app (solo se quitó la firma del dibujo). El color (el de la
  // portada) y el brillo son añadidos. Va más pequeño (KS), abajo a la
  // derecha, asomando sobre el disco, y sin relleno: entre sus caracteres se
  // ve lo de atrás.
  const ART = ["          /           /", "         /' .,,,,  ./", "        /';'     ,/", "       / /   ,,//,`'`", "      ( ,, '_,  ,,,' ``",
    "      |    /@  ,,, ;\" `", "     /    .   ,''/' `,``", "    /   .     ./, `,, ` ;", " ,./  .   ,-,',` ,,/''\\,'", "|   /; ./,,'`,,'' |   |",
    "|     /   ','    /    |", " \\___/'   '     |     |", "   `,,'  |      /     `\\", "        /      |        ~\\", "       '       (", "      :",
    "     ; .         \\--", "   :   \\         ;"];
  const KS = 0.44, CW = LETRA_KAIJU_PX.ancho * KS, CH = LETRA_KAIJU_PX.alto * KS;
  const AX = ESCENA_PX.ancho - COLUMNAS_KAIJU * CW - MARGEN_KAIJU_PX.derecha, AY = ESCENA_PX.alto - ART.length * CH - MARGEN_KAIJU_PX.abajo;
  // En el pecho, en pequeño, la A en un círculo: el arte braille que pasó el usuario, como texto tal cual.
  const PECHO = `⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⣾⡄⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢀⣼⣿⣧⣶⣶⣶⣦⣤⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⣠⣾⢿⣿⣿⣿⣏⠉⠉⠛⠛⠿⣷⣕⠀⠀⠀⠀⠀⠀⢀⡀
⠀⠀⠀⠀⣠⣾⢝⠄⢀⣿⡿⠻⣿⣄⠀⠀⠀⠀⠈⢿⣧⡀⣀⣤⡾⠀⠀⠀
⠀⠀⠀⢰⣿⡡⠁⠀⠀⣿⡇⠀⠸⣿⣾⡆⠀⠀⣀⣤⣿⣿⠋⠁⠀⠀⠀⠀
⠀⠀⢀⣷⣿⠃⠀⠀⢸⣿⡇⠀⠀⠹⣿⣷⣴⡾⠟⠉⠸⣿⡇⠀⠀⠀⠀⠀
⠀⠀⢸⣿⠗⡀⠀⠀⢸⣿⠃⣠⣶⣿⠿⢿⣿⡀⠀⠀⢀⣿⡇⠀⠀⠀⠀⠀
⠀⠀⠘⡿⡄⣇⠀⣀⣾⣿⡿⠟⠋⠁⠀⠈⢻⣷⣆⡄⢸⣿⡇⠀⠀⠀⠀⠀
⠀⠀⠀⢻⣷⣿⣿⠿⣿⣧⠀⠀⠀⠀⠀⠀⠀⠻⣿⣷⣿⡟⠀⠀⠀⠀⠀⠀
⢀⣰⣾⣿⠿⣿⣿⣾⣿⠇⠀⠀⠀⠀⠀⠀⠀⢀⣼⣿⣿⣅⠀⠀⠀⠀⠀⠀
⠀⠰⠊⠁⠀⠙⠪⣿⣿⣶⣤⣄⣀⣀⣀⣤⣶⣿⠟⠋⠙⢿⣷⡄⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⢀⣿⡟⠺⠭⠭⠿⠿⠿⠟⠋⠁⠀⠀⠀⠀⠙⠏⣦⠀⠀⠀
⠀⠀⠀⠀⠀⠀⢸⡟⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀`;
  const PECHO_COL = 11.8, PECHO_FILA = 16; // centro, en celdas del kaiju
  const PECHO_COLUMNAS_UTILES = 28, PECHO_COLUMNAS = 33;   // el ancho útil del pecho (la última línea trae espacios de más)
  // Otra figura junto al disco: la hydra, arte braille que pasó el usuario. Se dibuja punto a punto en SVG (así no
  // depende de la letra del sistema), solo su contorno y sus líneas interiores (a trazo, como el dragón, no rellena), en
  // neón y sin tocar el disco, con la A del pecho del dragón en la base de las cabezas.
  const HYDRA = `⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡀⠀⠀⠀⠀⢠⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠻⣦⡀⠀⢸⣆⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⣠⣦⣤⣀⣀⣤⣤⣀⡀⠀⣀⣠⡆⠀⠀⠀⠀⠀⠀⠤⠒⠛⣛⣛⣻⣿⣶⣾⣿⣦⣄⢿⣆⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠸⠿⢿⣿⣿⣿⣯⣭⣿⣿⣿⣿⣋⣀⠀⠀⠀⠀⠀⠀⣠⣶⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣷⣤⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠙⢿⣿⣿⡿⢿⣿⣿⣿⣿⣿⣓⠢⠄⢠⡾⢻⣿⣿⣿⣿⡟⠁⠀⠀⠈⠙⢿⣿⣿⣯⡻⣿⡄⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠉⠉⠀⠀⠀⠙⢿⣿⣿⣿⣷⣄⠁⠀⣿⣿⣿⣿⣿⡇⠀⠀⠀⠀⠀⢸⣿⣿⣿⣿⣿⣷⣄⡀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⣿⣿⣿⣷⣌⢧⠀⣿⣿⣿⣿⣿⣿⣄⠀⠀⠀⠀⢀⠉⠙⠛⠛⠿⣿⣿⣿⡆⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣿⣿⣿⣿⣿⡀⠠⢻⡟⢿⣿⣿⣿⣿⣧⣄⣀⠀⠘⢶⣄⣀⠀⠀⠈⢻⠿⠁⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣸⣿⣿⣿⣿⣾⠀⠀⠀⠻⣈⣙⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⡿⣷⣦⡀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠈⠲⣄⠀⠀⣀⡤⠤⠀⠀⠀⢠⣿⣿⣿⡿⣿⠇⠀⠀⠐⠺⢉⣡⣴⣿⣿⣿⣿⣿⣿⣿⡿⢿⣿⣿⣿⣶⣿⣿⣿⣶⣶⡀⠀⠀⠀
⠀⠀⠀⠀⢠⣿⣴⣿⣷⣶⣦⣤⡀⠀⢸⣿⣿⣿⠇⠏⠀⠀⠀⢀⣴⣿⣿⣿⣿⣿⠟⢿⣿⣿⣿⣷⠀⠹⣿⣿⠿⠿⠛⠻⠿⣿⠇⠀⠀⠀
⠀⠀⠀⣠⣿⣿⣿⣿⣿⣿⣿⣷⣯⡂⢸⣿⣿⣿⠀⠀⠀⠀⢀⠾⣻⣿⣿⣿⠟⠀⠀⠈⣿⣿⣿⣿⡇⠀⠀⣀⣀⡀⠀⢠⡞⠉⠀⠀⠀⠀
⠀⠀⢸⣟⣽⣿⣯⠀⠀⢹⣿⣿⣿⡟⠼⣿⣿⣿⣇⠀⠀⠀⠠⢰⣿⣿⣿⣿⡄⠀⠀⠀⣸⣿⣿⣿⡇⠀⢀⣤⣼⣿⣷⣾⣷⡀⠀⠀⠀⠀
⠀⢀⣾⣿⡿⠟⠋⠀⠀⢸⣿⣿⣿⣿⡀⢿⣿⣿⣿⣦⠀⠀⠀⢺⣿⣿⣿⣿⣿⣄⠀⠀⣿⣿⣿⣿⡇⠐⣿⣿⣿⣿⠿⣿⣿⡿⣦⠀⠀⠀
⠀⢻⣿⠏⠀⠀⠀⠀⢠⣿⣿⣿⡟⡿⠀⠀⢻⣿⣿⣿⣷⣤⡀⠘⣷⠻⣿⣿⣿⣿⣷⣼⣿⣿⣿⣿⣇⣾⣿⣿⣿⠁⠀⢼⣿⣿⣿⣆⠀⠀
⠀⠀⠈⠀⠀⠀⠀⠀⢸⣿⣿⣿⡗⠁⠀⠀⠀⠙⢿⣿⣿⣿⣿⣷⣾⣆⡙⣿⣿⣿⣿⣿⣿⣿⣿⣿⠌⣾⣿⣿⣿⣆⠀⠀⠀⠉⠻⣿⡷⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢸⣿⣿⣿⣷⣄⠀⠀⠀⠀⠀⠈⠻⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⡏⠀⠘⣟⣿⣿⣿⡆⠀⠀⠀⠀⠙⠁⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠻⣿⣿⣿⣿⣿⣶⣤⣤⣤⣀⣠⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⡿⠀⠀⠀⢈⣿⣿⣿⡇⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠙⠿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣟⣠⣤⣤⣶⣿⣿⣿⠟⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⢀⣠⣤⣄⠀⠠⢶⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣟⡁⠀⠀⠀⠀⠀⠀⠀⠀⠀
⢀⣀⠀⣠⣀⡠⠞⣿⣿⣿⣿⣶⣾⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣴⣿⣷⣦⣄⣀⢿⡽⢻⣦
⠻⠶⠾⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠋`;
  // alto: en px de la escena; abiertaAbajo: sin el borde de abajo (se pierde en lo oscuro, como el dragón);
  // sello: esquina y lado de la A, en puntos braille de la figura.
  const FIGURAS = Object.freeze({
    dragon: Object.freeze({ nombre: "Dragón" }),
    hydra: Object.freeze({ nombre: "Hydra", arte: HYDRA, alto: 165, abiertaAbajo: true, sello: Object.freeze({ x: 43, y: 62, lado: 24 }) }),
  });
  const FIGURA_AL_AZAR = "azar";
  // Braille: 2 × 4 puntos por carácter; el bit de cada punto, en orden, es su [columna, fila].
  const BRAILLE = Object.freeze({
    BASE: 0x2800, ANCHO: 2, ALTO: 4, BITS: [[0, 0], [0, 1], [0, 2], [1, 0], [1, 1], [1, 2], [0, 3], [1, 3]],
    PUNTO_RADIO: 0.42,                        // del paso entre puntos
    SELLO_UMBRAL: 0.5,                        // al reducir la A: parte de su celda que debe estar llena (trazo fino)
    SELLO_AIRE: 1,                            // puntos libres alrededor del círculo de la A
    HOLGURA_DISCO_PX: 6,                      // aire mínimo entre la figura y el borde del disco (px de la escena)
    ENCOGE: 0.97,                             // si roza el disco, se encoge en pasos de un 3 %…
    MAX_ENCOGIDOS: 30,                        // …como mucho estas veces
  });
  const RUGIDO_PAUSA_MS = 5000, RUGIDO_MS = 750, ASENTIR_MS = 550;
  const SERIF = "'Times New Roman', 'Liberation Serif', Times, serif";
  // Tono por defecto (0–360) y su color, cuando no hay otro del que sacarlo.
  const TONO_POR_DEFECTO = 28, COLOR_POR_DEFECTO = "#ff7a1a";
  const TONO_GRIS = 40;                       // portada en blanco y negro: grises algo cálidos
  // HSL → RGB (la fórmula de CSS Color 4): 12 tramos de 30°; R, G y B salen de los desfases 0, 8 y 4.
  const HSL_TRAMOS = 12, HSL_DESFASE = Object.freeze({ r: 0, g: 8, b: 4 }), HSL_SUBIDA = 3, HSL_BAJADA = 9;
  // RGB → tono: seis sectores de 60°; el verde empieza en el 2 y el azul en el 4.
  const SECTORES_TONO = 6, SECTOR_VERDE = 2, SECTOR_AZUL = 4;
  // Papel deslavado del disco: texturas de ruido (fbm) que se calculan una vez.
  const VINILO = Object.freeze({
    SEMILLA_MANCHA: 11, SEMILLA_PAPEL: 29, SEMILLA_GRANO: 47,
    FBM_FRECUENCIA: 2.03,                     // cada octava, un poco más del doble (no cuadra con la anterior)
    MANCHA_ESCALA: 4.2, MANCHA_OCTAVAS: 6,    // la mancha («continentes») en tinta oscura
    PAPEL_ESCALA: 2.4, PAPEL_OCTAVAS: 4,      // zonas más desteñidas del papel
    GRANO_ESCALA: 0.9, GRANO_AZAR: 0.9,
    PX_POR_MOTA: 260,                         // motas donde la tinta de las letras no agarró
    MOTA_ALFA_MIN: 0.35, MOTA_ALFA_RANGO: 0.6, MOTA_RADIO_MIN: 0.4, MOTA_RADIO_RANGO: 1.3,
  });
  // Texto sobre un arco (llena el 98 %) y texto centrado: encogen la letra hasta que cabe.
  const ARCO_LLENO = 0.98, ARCO_LETRA_MIN_PX = 9, ARCO_ENCOGE = 0.92;
  const CENTRADO_INTENTOS = 8, CENTRADO_ENCOGE = 0.9;
  // Etiqueta del disco. Proporciones del radio R del disco salvo que se diga otra cosa.
  const ETIQUETA = Object.freeze({
    SATURACION_GRIS: 0.18, SATURACION_FUERTE: 1.25,
    PAPEL: { s: 36, l: 42, lFuerte: 36 }, TINTA: { s: 30, l: 7 }, ARO: { s: 24, l: 8 },   // HSL del tono
    DESTENIDO: [214, 206, 186], CREMA: "#efe7d0",
    RADIO_INTERIOR: 0.79,                     // dentro, la etiqueta (Rin); fuera, el aro oscuro
    CELDA_TRAMA_PX: 4.2,                      // la trama de puntos, a 45°
    BORDE_DESDE: 0.93, BORDE_ANCHO: 0.1, BORDE_RUIDO: 1.6,   // del radio interior: el borde de la etiqueta, en trama
    PORTADA_UMBRAL: 0.92, PORTADA_CONTRASTE: 1.15, PORTADA_RUIDO: 0.25,
    MANCHA_CORTE: 0.06,                       // sin portada: la mancha del ruido
    PUNTO_RADIO: 0.72, COBERTURA_LLENA: 0.97, COBERTURA_VACIA: 0.03,
    VARIACION_MANCHA: 0.8, VARIACION_PAPEL: 0.3,
    LETRAS_CODIGO: 3, CODIGO_BASE: 1000, CODIGO_RANGO: 9000,   // ACR-1000…9999
    CODIGO_SIN_ALBUM: "ACR",   // letras del código si el álbum no tiene ninguna, o si lo que suena no está en la biblioteca
    FORMATO_DESCONOCIDO: "—",  // recuadro del formato si lo que suena no está en la biblioteca
    TEXTO_ARCO_RADIO: 0.895, TEXTO_ARCO_MARGEN_RAD: 0.42, TEXTO_ARCO_LETRA: 0.056,
    TITULO: { y: 0.43, letra: 0.23, ancho: 1.25 }, ARTISTA: { y: 0.25, letra: 0.12, ancho: 1.35 }, PISTAS: { y: 0.15, letra: 0.06, ancho: 1.2 },
    FORMATO: { x: 0.6, y: 0.04, cajaX: 0.11, cajaY: 0.06, cajaAncho: 0.22, cajaAlto: 0.085, letra: 0.055, ancho: 0.19 },
    FORMATO_TRAZO_PX: 1.6,
    SELLO: { y: 0.1, radio: 0.045, letra: 0.04, texto: 0.115 },
    NOMBRE: { letra: 0.064, x: 0.58, y: 0.06, base: 0.35 },   // «ACRACIA» con la A del anarquismo
    A_RADIO: 0.56, A_HUECO: 0.34, A_ALTURA: 0.34,   // de la letra; el dibujo es el del botón «Acracia» (index.html, #btn-banda)
    A_CIRCULO: 0.34,                          // el trazo del círculo, del radio (estilo.css, --banda-trazo-a)
    MAX_PISTAS: 22, LISTA_PASO: 0.057, LISTA_ALTO: 0.58, LISTA_Y: 0.17, LISTA_ANCHO: 0.86, LISTA_LETRA: 0.05, LISTA_LETRA_PASO: 0.88,
    ALFA_OTRAS_PISTAS: 0.8, ALFA_IMPRESO: 0.93,
    DESLAVADO: { base: 0.07, umbral: 0.4, min: 0.25, rango: 0.75, luz: 2.2, grano: 15, gris: 0.18 },
    DESTENIDO_MEDIO: 0.15,                    // lo que destiñe el papel de media: con eso sale el tono que se ve
    ROZADURAS: 14, SEMILLA_ROZADURAS: 91,
    ROZADURA: { radio: 0.35, radioAzar: 600, anguloAzar: 628, largo: 0.4, largoAzar: 120, alfa: 0.04, alfaAzar: 60, color: "230,222,200" },
    // el agujero del eje: algo mayor que un simple punto, sin llegar al hueco entero de un CD
    AGUJERO: 0.07,
  });
  // Relieve del centro (capa que no gira), a la escala de 448 px.
  const RELIEVE = Object.freeze({
    ANILLO: 0.3, AGUJERO: ETIQUETA.AGUJERO, LUZ_RAD: Math.PI * 1.25,   // la luz, arriba a la izquierda
    TRAMOS: 48, TRAMO_LARGO: 1.15, CURVA_BRILLO: 1.6,   // cada tramo, algo más largo: sin rendijas
    BRILLO: "255,250,238", SOMBRA: "0,0,0",
    // Cada aro: alrededor del anillo o del agujero, cuánto más afuera, ancho y difuminado (px a 448), color y fuerza.
    AROS: [
      { en: "anillo", fuera: 0, ancho: 2, difumina: 0.9, brillo: true, fuerza: 0.32, haciaLuz: true },
      { en: "anillo", fuera: 0, ancho: 0.7, difumina: 0, brillo: true, fuerza: 0.55, haciaLuz: true },
      { en: "anillo", fuera: 0.9, ancho: 1.8, difumina: 1, brillo: false, fuerza: 0.32, haciaLuz: false },
      { en: "agujero", fuera: 0.9, ancho: 1.3, difumina: 0.6, brillo: false, fuerza: 0.3, haciaLuz: true },
      { en: "agujero", fuera: 0.9, ancho: 1, difumina: 0.5, brillo: true, fuerza: 0.18, haciaLuz: false },
    ],
  });


  // ---------------------------------------------------------------- iluminación y recorrido
  const SILENCIO_AMPLITUD = 1e-5, SILENCIO_DB = -100, DB_POR_DECADA = 20;
  const MEDIDOR_RANGO_DB = 60;                // de −60 a 0 dB, con más sitio arriba (curva cuadrática)
  const AMPLITUD_MAX = 1.5, AMPLITUD_RECORTE = 0.99995;
  const PICO_BAJA = 0.35;   // parte de la diferencia que sigue por lectura
  const CAIDA_EN_SILENCIO = 0.02;             // por segundo, sin sonar
  const DPR_MAX = 2;
  const CELDA = 6;
  const RECORRIDO = Object.freeze({
    X0_PX: 8, MIN_CELDAS: 8, MARGEN_DER_PX: 20, ALTO: 0.62, ALTO_MIN_PX: 8,
    VIDA_SUBE: 0.08, VIDA_BAJA: 0.05, ALFA_TRAMA: 0.3, TINTA_BLANCA: "#f0f0f0", HILO: "#000",
    HILO_FASE: 4, HILO_ONDA: 0.22, HILO_ONDA_LENTA: 0.05, HILO_FASE_LENTA: 0.4, HILO_AMP_LENTA: 1.2,
    HILO_SIN_NIVEL: 0.3, HILO_GANANCIA: 1.2, HILO_CERCA_PX: 30, HILO_CERCA_MIN: 0.2,
    CURSOR_ENCENDIDO: 0.55, CURSOR_X_PX: 8, CURSOR_ANCHO_PX: 6, CURSOR_ALTO_PX: 2,
    CORCHETE_IZQ_PX: 5, CORCHETE_DER_PX: 4,
    FRACCION_MAX: 0.999,
  });
  const PASOS_BARRA = 1000;                   // la barra de avance (#barra) va de 0 a 1000
  const DT_MAX_S = 0.3;                       // tras una pausa larga, como mucho este salto
  // Giro del disco
  const RPM_MAX = 78, RPM_POR_DEFECTO = 3.5, GRADOS_POR_RPM_S = 6;   // 1 rpm = 6° por segundo
  const GIRO = Object.freeze({ DT_MAX_S: 0.25, QUIETO_GRADOS: 0.01, MAX_POR_CUADRO: 40, VUELTAS_ATRASO: 2,
    ARRANQUE_S: 0.45, FRENADO_S: 0.7 });   // como un tocadiscos: de quieto a su velocidad y de su velocidad a quieto
  // El título de lo que suena se teclea al cambiar, con un cursor: rápido, nunca más de MAX_MS.
  const TECLEO = Object.freeze({ MS_POR_LETRA: 14, MAX_MS: 300, CURSOR: "█" });
  // Los datos de debajo (artista · álbum · pista) se descifran a la vez: delante de lo ya resuelto, una ventana corta
  // de símbolos tenues que cambian a saltos (cada CAMBIO_MS), nunca más de MAX_MS.
  const DESCIFRADO = Object.freeze({ MS_POR_LETRA: 10.5, MAX_MS: 570, VENTANA: 4, CAMBIO_MS: 50, GLIFOS: "#%&*+=<>/" });
  window.DESCIFRADO = DESCIFRADO;   // también lo usa lo escrito en BUSCAR (barra-sup.js)
  // Consignas: en la biblioteca, por cada minuto sin tocar nada hay esta probabilidad de que una se teclee en el
  // visor en lugar de lo que suena. Se va sola a los DURA_MS, al tocar algo o al cambiar de pista. Se teclean más
  // despacio que el título.
  const CONSIGNA = Object.freeze({ MINUTO_MS: 60000, PROBABILIDAD: 0.03, MS_POR_LETRA: 32, MAX_MS: 2400, DURA_MS: 20000 });
  const CONSIGNAS = Object.freeze([
    "Armate, organizate y rebélate",
    "La única iglesia que ilumina es la que arde.",
    "El pico y la pala son tan importantes como el rifle.",
    "Al fascismo no se le discute, se le destruye.",
    "Abolición de la producción y un mundo dedicado a lo contrario, al juego, con eso sueño",
    "Non esiste il lavoro liberato",
    "Basta un amo en el cielo para que haya mil en la tierra.",
    "La pasión por la destrucción es también una pasión creativa",
    "¡Destruye las prisiones, aniquila la burocracia, suprime todo poder de Estado!",
    "La naturaleza del hombre es anarquista: Se opone a todo lo que tiende a encarcelarlo.",
    "Solo la alegría será incontrolable; multiplicará mil veces el impulso creativo de la revolución",
    "Qué locura el amor al trabajo",
  ]);

  // ---------------------------------------------------------------- color, paleta y tamaño
  const TEMAS = ["CENIZA", "AZUL", "LUNA", "LLUVIA", "FLOR", "ST3"];
  const NOMBRE_TEMA = { CENIZA: "Ceniza", AZUL: "Azul", LUNA: "Luna", LLUVIA: "Lluvia", FLOR: "Flor", ST3: "ST3" };
  const SECTOR_TONO_GRADOS = 15, SECTORES_PORTADA = 24;   // el tono de la portada, por sectores de 15°
  const COLOR_PORTADA = Object.freeze({
    SATURACION_MIN: 0.25, BRILLO_MIN: 0.2, DIFERENCIA_MIN: 40,   // un punto «con color»
    SATURACION_FUERTE: 0.45,
    PARTE_CON_COLOR: 0.05, PARTE_FUERTE: 0.02,   // de la portada
  });
  const AZUL_CENTRO = 245, AZUL_ANCHO = 55, AZUL_ACLARA = 12;   // los azules se aclaran para leerse sobre negro
  const TONO_CONTRASTE = 165;                 // el segundo color, casi opuesto
  const TRANSICION_COLOR = Object.freeze({ PASOS: 6, PASO_MS: 80 });
  const ACENTO = Object.freeze({
    gris: { a: [8, 62, 50], field: [12, 80, 70], b: [6, 48, 40] },    // [saturación, luz, luz con «fuertes»]
    normal: { a: [92, 56], field: [96, 70], b: [85, 60] }, fuerte: { a: [100, 45], field: [100, 57], b: [100, 46] },
  });
  const DISCO_PCT = Object.freeze({ min: 60, max: 140, paso: 5, porDefecto: 100 });
  const TEXTO_PX = Object.freeze({ min: 12, max: 24, paso: 2 });

  // ---------------------------------------------------------------- teclado, eco de la búsqueda y reposo
  const TECLAS = { F2: "btn-salida", F3: "btn-vista", F4: "btn-anterior", F5: "btn-play", F6: "btn-siguiente", F7: "btn-peq", F10: "btn-opciones" };
  const TECLA_HUNDIDA_MS = 130;
  const SALTO_S = 5, SALTO_LARGO_S = 30;      // ←/→ dentro del álbum (con Mayús, el largo)
  const ECO = Object.freeze({ DISUELVE_MS: 700, ESPERA_MS: 1000, AL_SALIR_MS: 400, LARGO_DESDE: 16 });
  const REPOSO_MS = 15000;
  const TECLA_REPOSO = "KeyV";             // en la lista de pistas de un álbum, lo abre sin esperar
  const REPOSO = Object.freeze({ APAGAR_MS: 650, ABRIR_MS: 700, VIAJE_MS: 1300, VUELTA_MS: 250, VUELVE_MS: 250, TRAGAR_CLIC_MS: 300, TEMBLOR_PX: 6, SONDEO_MS: 1000, SIN_FOCO_SONDEOS: 2 });
  // En el reposo, la barra de avance del transporte se dibuja a su tamaño en un lienzo aparte y se amplía a píxeles enteros,
  // con el título de la pista encima y un rodillo de refresco que baja despacio. Medidas «_PX»: píxeles de la barra.
  const REPOSO_BARRA = Object.freeze({
    ESCALA: 2,                  // cada píxel de la barra ocupa 2 × 2 px (× la densidad de la pantalla, redondeado)
    ALTO_PX: 32,                // el alto de la barra del transporte (.g-spine canvas: 2em)
    ANCHO: 0.65,                // ancho ya ampliado, en parte del ancho de la pantalla
    HUECO_DISCO: 0.075,         // del disco a la barra, en parte del alto de la pantalla
    LETRA: 0.6,                 // alto del título, en parte del alto de la barra
    LETRA_ESPACIADO: "0.08em",  // como el título del transporte (.nowtitle)
    LETRA_AJUSTE_X: 0.04,       // el espaciado tras la última letra la descentra: se compensa (en partes del alto de la letra)
    LETRA_AJUSTE_Y_PX: 0.5,     // la caja de la letra va algo alta respecto al centro de la barra
    LETRA_MARGEN_PX: 12,        // a cada lado del título, dentro de los corchetes (si no cabe, la letra encoge)
    CONTORNO_PX: 2,             // contorno del título, para que se lea sobre lo lleno y sobre la trama
    RODILLO_PERIODO_S: 6,       // cada cuánto baja
    RODILLO_RECORRIDO: 1.3,     // lo que recorre en cada pasada, en altos de la barra (empieza encima y acaba debajo)
    RODILLO_ANTES: 0.15,        // dónde empieza, en altos de la barra por encima de ella
    RODILLO_MEDIA_PX: 3.5,      // media altura de la franja
    RODILLO_LUZ: 0.2,           // lo que aviva en el centro de la franja
    RODILLO_LADO_PX: 1,         // lo que empuja de lado en el centro de la franja
  });
  // La figura junto al disco (Opciones › Disco › Figura) asoma grande por la esquina de abajo a la derecha.
  const REPOSO_FIGURA = Object.freeze({
    ESCENA_ALTO: 0.85,          // alto de la escena del disco y la figura (583 × 448), en parte del alto de la pantalla…
    PROPORCION: 16 / 9,         // …o, en una pantalla más estrecha que esto, del ancho entre esta proporción (que no pise la barra)
    MARGEN_DER: 0.045,          // del borde derecho de la figura al de la pantalla, en parte del ancho
    ASOMA: 0.033,               // lo que queda cortado por abajo, en parte del alto
  });

  const win = $("win");
  const sleeve = $("sleeve");
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  window.sinMovimiento = still;
  const css = (v) => getComputedStyle(document.body).getPropertyValue(v).trim();
  const pad = (n) => String(n).padStart(2, "0");
  const hash = (x, y, s) => {
    let h = (x * HASH.PRIMO_X + y * HASH.PRIMO_Y + s * HASH.PRIMO_SEMILLA) | 0;
    h = (h ^ (h >>> HASH.DESPLAZA_1)) * HASH.MEZCLA | 0;
    return (h ^ (h >>> HASH.DESPLAZA_2)) >>> 0;
  };
  const hashTexto = (t) => {
    let h = FNV_BASE;
    for (let i = 0; i < t.length; i++) h = Math.imul(h ^ t.charCodeAt(i), FNV_PRIMO);
    return h >>> 0;
  };

  // Preferencias de la pantalla (color, paleta, tamaño del texto). Solo
  // comodidad: sin almacenamiento todo funciona igual.
  const prefs = (() => {
    try {
      return JSON.parse(localStorage.getItem("hifi-consola") || "{}") || {};
    } catch (_) {
      return {};
    }
  })();
  const guardarPrefs = () => {
    try {
      localStorage.setItem("hifi-consola", JSON.stringify(prefs));
    } catch (_) { /* sin almacenamiento */ }
  };

  // ================================================================ vistas

  let vistaActual = "ahora";
  let vistaAntes = "ahora";
  // Una elección posterior invalida la apertura aunque el disco siga pintándose.
  let abriendo = null;
  function cancelarApertura() {
    abriendo = null;
    window.ventanaAlbum.cancelar();
  }
  // "ahora" (reproducción), "lib" (biblioteca) o "peq". null: la anterior.
  function vista(v) {
    if (v == null) v = vistaAntes === "peq" || vistaAntes === vistaActual ? "ahora" : vistaAntes;
    if (v === vistaActual) return;
    if (abriendo || v !== "ahora") cancelarApertura();
    // del álbum a la biblioteca: la ventana del álbum se encoge hasta su portada (ventana-album.js)
    const cierraAlbum = !still && vistaActual === "ahora" && v === "lib" && claveVista != null;
    const pantallaAlbum = cierraAlbum ? sleeve.getBoundingClientRect() : null;
    if (vistaActual === "lib") portadas.pedirEnOrden([]);
    if (vistaActual === "peq" && window.peqAlSalir) window.peqAlSalir();
    vistaAntes = vistaActual;
    vistaActual = v;
    sleeve.dataset.view = v;
    win.dataset.vista = v;
    $("ahora").hidden = v !== "ahora";
    $("lib").hidden = v !== "lib";
    $("peq").hidden = v !== "peq";
    $("btn-peq").setAttribute("aria-pressed", String(v === "peq"));
    const enLib = v === "lib";
    $("btn-vista").title = enLib ? "Volver a la reproducción (F3)" : "Biblioteca (F3)";
    $("btn-vista").setAttribute("aria-label", enLib ? "Volver a la reproducción" : "Biblioteca");
    cerrarPops();
    // al entrar en el álbum, su color en el acto; al salir, se pasa poco a poco al del disco que suena
    seguirColor(v !== "ahora");
    if (enLib) {
      pintarBiblioteca();
      if (!$("buscar").matches(":focus") && modoLib === "albumes") {
        // Donde estabas (pintarBiblioteca ya la colocó); solo la primera vez, sin posición guardada, va a lo que suena.
        const destino = libSel ?? (hayPosicion || estadoRepro === "detenido" ? null : claveDePista.get(sonandoId));
        // el disco del que vuelves solo hace mover la rejilla si no se ve nada de él (la barra de abajo pudo crecer)
        const pos = destino != null ? posicionDe.get(destino) : null;
        const b = pos == null ? null : seVeAlgo(pos) ? rejilla.querySelector(`[data-pos="${pos}"]`) : irAlbum(pos);
        if (b && destino === libSel) b.focus({ preventScroll: true });
      }
    } else rejillaOculta = true;
    if (v === "ahora") {
      pintarAhora();
      requestAnimationFrame(fitArt);
    }
    if (cierraAlbum) {
      const clave = claveVista;
      window.ventanaAlbum.cerrar(pantallaAlbum, () => portadaEnRejilla(clave));
    }
  }
  window.consolaVista = vista;
  // La pantalla del álbum: el pozo negro (.sleeve) tal como queda en la vista del álbum, donde ya no está la barra de
  // arriba de la biblioteca (#sup) y la pantalla sube hasta su sitio.
  function pantallaDelAlbum() {
    const pozo = sleeve.getBoundingClientRect(), pantalla = sleeve.parentElement.getBoundingClientRect(), sup = $("sup").getBoundingClientRect();
    const arriba = (sup.height ? Math.min(sup.top, pantalla.top) : pantalla.top) + (pozo.top - pantalla.top);
    return { left: pozo.left, top: arriba, width: pozo.width, height: pozo.bottom - arriba };
  }
  // La portada de un disco en la rejilla, si se ve; si no, null.
  function portadaEnRejilla(clave) {
    if (vistaActual !== "lib" || modoLib !== "albumes") return null;
    const pos = posicionDe.get(clave);
    const lienzo = pos != null && seVeAlgo(pos) ? rejilla.querySelector(`[data-pos="${pos}"] canvas`) : null;
    return lienzo ? lienzo.getBoundingClientRect() : null;
  }
  // Salir del álbum a la lista de álbumes (la tecla ‹ Álbumes y Esc).
  function volverAlbumes() {
    if (modoLib !== "albumes") modo("albumes", true);
    vista("lib");
  }
  $("ah-volver").addEventListener("click", volverAlbumes);

  $("btn-vista").addEventListener("click", () => vista(vistaActual === "lib" ? "ahora" : "lib"));
  $("btn-peq").addEventListener("click", () => {
    if (vistaActual === "peq") window.peqCerrar && window.peqCerrar();
    else if (window.peqAbrir) window.peqAbrir();
  });
  // Clic derecho: enciende o apaga el ecualizador sin abrirlo (por el camino del interruptor, con el aviso de volumen);
  // la marca ■ lo refleja.
  $("btn-peq").addEventListener("contextmenu", async (e) => {
    e.preventDefault();
    const activado = window.peqActivado && window.peqActivado();
    if (typeof activado !== "boolean" || !window.peqPonerActivado) return;
    await window.peqPonerActivado(!activado);
    pintarMarcaEq();
  });
  // Marca del Ecualizador en el menú fijo; con la EQ apagada, sus dos opciones
  // de «dónde se aplica» se ven apagadas (siguen pudiéndose pulsar para volver de Windows).
  function pintarMarcaEq() {
    const peqOn = window.peqActivado ? window.peqActivado() : $("peq-activado").checked;
    $("btn-peq").classList.toggle("encendido", !!peqOn);
    $("modo-eq").classList.toggle("apagada", !peqOn && !document.body.classList.contains("modo-sistema"));
  }

  // ================================================================ álbumes

  let albumes = [];            // [{k, clave, album, artista, pistas, muestra, duracion}]
  let porClave = new Map();
  let claveDePista = new Map();
  let porArtista = new Map();
  const opcionesPorTipo = new Map();
  let pistasAgrupadas = null;  // el array `pistas` del que salen
  // Tono de la portada de cada álbum ya medido (clave → {tono, gris}, o null sin carátula): para el color de la
  // interfaz fuera del álbum, que es el del disco que suena.
  const tonosAlbum = new Map();

  function agrupar() {
    if (pistasAgrupadas === pistas) return;
    if (pistasAgrupadas) {
      if (abriendo) cancelarApertura();
      preparando = null;
      listaRejilla = filtradosMapa = halladas = [];
      todosEnOrden = [];
      ordenAlbumes = null;
      retirarBotones();
      contenedor.dispatchEvent(new Event("coleccion"));
      listaPendiente = true;
      otrosDe = null;
      portadaDe = null;
      tonosAlbum.clear();
    }
    pistasAgrupadas = pistas;
    albumes = [];
    porClave = new Map();
    claveDePista = new Map();
    porArtista = new Map();
    opcionesPorTipo.clear();
    // Un álbum = mismo nombre y mismo artista del álbum, O mismo nombre y misma carpeta. Lo segundo junta
    // las pistas con invitados cuando falta la etiqueta de artista del álbum («Röyksopp» y «Röyksopp &
    // Susanne Sundfør» en Oh, Lover). Las subcarpetas CD1/Disco 2 cuentan como la carpeta del álbum.
    const raiz = new Map();
    const buscar = (k) => {
      while (raiz.get(k) !== k) {
        const padre = raiz.get(k);
        raiz.set(k, raiz.get(padre));
        k = padre;
      }
      return k;
    };
    const unir = (a, b) => {
      if (!raiz.has(a)) raiz.set(a, a);
      if (!raiz.has(b)) raiz.set(b, b);
      const ra = buscar(a), rb = buscar(b);
      if (ra !== rb) raiz.set(rb, ra);
    };
    // Nombres comparados sin mayúsculas, acentos ni signos: «Where Do We Go?» y «Where Do We Go» (el «?» que se
    // pierde al pasar por nombres de archivo de Windows) son el mismo álbum. Lo que va entre paréntesis sigue contando.
    const carpeta = (p) => {
      const partes = String(p.ruta || "").replace(/\\/g, "/").split("/");
      partes.pop();
      if (partes.length > 1 && /^(cd|dis[ck]o?|disk)[\s._-]*\d+$/i.test(partes[partes.length - 1])) partes.pop();
      return partes.join("/").toLowerCase();
    };
    // Normalizar una vez por pista y reutilizar las claves en la segunda pasada.
    const claves = new Array(pistas.length);
    let album = "", ultimaCarpeta = null;
    for (let i = 0; i < pistas.length; i++) {
      const p = pistas[i], anterior = pistas[i - 1];
      // La biblioteca suele llegar en bloques del mismo artista y álbum.
      const mismoAlbum = anterior && anterior.album === p.album;
      if (!mismoAlbum) album = textoLlano(p.album);
      const repetida = mismoAlbum && anterior.artista_album === p.artista_album;
      const clave = repetida ? claves[i - 1] : textoLlano(p.artista_album) + "\u0000" + album;
      claves[i] = clave;
      if (p.ruta && album) {
        const dir = carpeta(p);
        if (!repetida || dir !== ultimaCarpeta) unir(clave, "\u0001" + album + "\u0000" + dir);
        ultimaCarpeta = dir;
      } else {
        ultimaCarpeta = null;
        if (!raiz.has(clave)) raiz.set(clave, clave);
      }
    }
    for (let i = 0; i < pistas.length; i++) {
      const p = pistas[i], clave = buscar(claves[i]);
      let a = porClave.get(clave);
      if (!a) {
        a = { k: albumes.length, clave, album: p.album || "Sin álbum", artista: p.artista_album || p.artista || "", pistas: [] };
        porClave.set(clave, a);
        albumes.push(a);
      }
      a.pistas.push(p);
      claveDePista.set(p.id, clave);
    }
    for (const a of albumes) {
      // El nombre más frecuente gana. En empate se prefiere el artista sin
      // invitados y el título que conserve más signos.
      const artistas = new Map(), nombres = new Map();
      const primerNombre = a.pistas[0].album || "";
      a.variantes = false;
      for (const p of a.pistas) {
        const artista = p.artista_album || p.artista || "";
        artistas.set(artista, (artistas.get(artista) || 0) + 1);
        if (p.album) nombres.set(p.album, (nombres.get(p.album) || 0) + 1);
        if ((p.album || "") !== primerNombre) a.variantes = true;
      }
      if (artistas.size > 1) a.artista = [...artistas].sort((x, y) => y[1] - x[1] || x[0].length - y[0].length)[0][0];
      if (nombres.size > 1) a.album = [...nombres].sort((x, y) => y[1] - x[1] || y[0].length - x[0].length)[0][0];
      const grupo = porArtista.get(a.artista);
      if (grupo) grupo.push(a);
      else porArtista.set(a.artista, [a]);

      // Una pista sin número de disco se trata como parte del primero.
      a.pistas.sort((x, y) => (x.disco || 1) - (y.disco || 1) || (x.numero ?? NUMERO_SIN_NUMERO) - (y.numero ?? NUMERO_SIN_NUMERO));
      a.variosDiscos = (a.pistas[0].disco || 1) !== (a.pistas.at(-1).disco || 1);
      // Guardar la primera pista de cada formato para los empates de frecuencia.
      const formatos = new Map();
      a.duracion = 0;
      for (const p of a.pistas) {
        a.duracion += p.duracion || 0;
        const f = formato(p), dato = formatos.get(f);
        if (dato) dato.cantidad++;
        else formatos.set(f, { cantidad: 1, muestra: p });
      }
      let mayor = 0;
      for (const { cantidad, muestra } of formatos.values()) {
        if (cantidad > mayor) { mayor = cantidad; a.muestra = muestra; }
      }
      a.mixto = formatos.size > 1;
    }
  }

  // ================================================================ filtro por artista o género

  // {tipo: "artista" | "genero", valor} o null. Lo ponen las filas del menú «Biblioteca ▾» (barra-sup.js).
  let filtroLib = null;
  const generosDe = (p) => String(p.genero || "").split(/\s*[;,\u0000]\s*|\s+\/\s+/).map((g) => g.trim()).filter(Boolean);
  const claveGenero = (g) => normalizar(g);
  // Formato elegido con la tecla Formato o escrito en la búsqueda (sale como sello en el campo, barra-sup.js): una
  // familia de formatos.js `familiaFormato` («FLAC», «DSF»…), una palabra de ALIAS_FORMATO («DSD», «M4A»…) o null. Se suma
  // al de artista o género y a lo escrito.
  let formatoLib = null, formatoPrueba = null;
  const pasaFormato = (p) => !formatoPrueba || formatoPrueba(p);
  function albumPasa(a) {
    if (formatoLib && !a.pistas.some(pasaFormato)) return false;
    if (!filtroLib) return true;
    if (filtroLib.tipo === "artista") return a.artista === filtroLib.valor;
    return a.pistas.some((p) => generosDe(p).some((g) => claveGenero(g) === filtroLib.k));
  }
  // para la tabla de pistas (app.js)
  window.pasaFiltroLib = (p) => {
    if (!pasaFormato(p)) return false;
    if (!filtroLib) return true;
    agrupar();
    if (filtroLib.tipo === "artista") {
      const a = porClave.get(claveDePista.get(p.id));
      return (a && a.artista === filtroLib.valor) || p.artista === filtroLib.valor;
    }
    return generosDe(p).some((g) => claveGenero(g) === filtroLib.k);
  };
  // Artistas (de los álbumes) o géneros con cuántos álbumes tiene cada uno, ordenados por nombre.
  window.opcionesFiltroLib = (tipo) => {
    agrupar();
    if (opcionesPorTipo.has(tipo)) return opcionesPorTipo.get(tipo);
    const filas = [];
    if (tipo === "artista") {
      for (const [nombre, discos] of porArtista) {
        if (nombre) filas.push({ clave: normalizar(nombre), nombre, cantidad: discos.length });
      }
    } else {
      const cuenta = new Map();
      for (const a of albumes) {
        const vistos = new Set();
        for (const p of a.pistas) {
          for (const nombre of generosDe(p)) {
            const k = claveGenero(nombre);
            if (vistos.has(k)) continue;
            vistos.add(k);
            const c = cuenta.get(k);
            if (c) c.cantidad++;
            else cuenta.set(k, { clave: k, nombre, cantidad: 1 });
          }
        }
      }
      for (const fila of cuenta.values()) filas.push(fila);
    }
    // Se normaliza cada nombre una vez, fuera del comparador.
    filas.sort((a, b) => a.clave.localeCompare(b.clave));
    const opciones = filas.map(({ nombre, cantidad }) => [nombre, cantidad]);
    opcionesPorTipo.set(tipo, opciones);
    return opciones;
  };
  window.filtroLib = () => filtroLib;
  // para «Revisar álbumes» (revisar.js)
  window.gruposAlbumes = () => { agrupar(); return albumes; };
  window.albumDePista = (id) => { agrupar(); return porClave.get(claveDePista.get(id)); };
  window.pistaSonando = () => sonandoId;
  window.formatoLib = () => formatoLib;
  window.ponerFormatoLib = (f) => {
    formatoLib = f || null;
    formatoPrueba = formatoLib ? pruebaFormato(formatoLib) : null;
    refiltrar();
  };
  window.ponerFiltroLib = (f) => {
    // k: el género ya normalizado, para no hacerlo en cada pista al filtrar
    filtroLib = f && f.valor ? { tipo: f.tipo, valor: f.valor, k: claveGenero(f.valor) } : null;
    refiltrar();
  };
  function refiltrar() {
    listaPendiente = true;
    referencia = null;       // otro filtro: desde arriba
    dibujarTabla();          // pistas (y, por consolaPistas, los álbumes)
    if (window.pintarDonde) window.pintarDonde();
    if (window.pintarFormato) window.pintarFormato();
  }

  // ================================================================ reproducción

  let claveVista = null;   // álbum de la pantalla de reproducción
  let sonandoId = null;
  let estadoRepro = "detenido";
  let externa = false;     // suena algo que no está en la biblioteca
  const escuchadas = new Set();
  window.pistaOida = (id) => escuchadas.has(id);   // la tabla de canciones halladas la marca con √, como el álbum

  function albumVisto() {
    agrupar();
    return porClave.get(claveVista) || porClave.get(claveDePista.get(sonandoId)) || albumes[0] || null;
  }

  // El álbum que se ve se quedó sin pistas (bajas.js): a la biblioteca.
  window.dejarAlbumVacio = () => {
    agrupar();
    if (vistaActual !== "ahora" || claveVista == null || porClave.has(claveVista)) return;
    claveVista = null; // su portada ya no está en la rejilla: la ventana no se encoge hacia ella
    vista("lib");
  };

  // Devuelve si el motor aceptó la orden.
  async function reproducirAlbum(a, i, inicio = false) {
    if (!a) return false;
    claveVista = a.clave;
    return reproducirDesde(a.pistas, i, inicio);
  }

  // F5 con todo parado: suena el álbum de la pantalla (o el elegido en la
  // biblioteca). En la lista de pistas decide app.js (la fila elegida).
  window.consolaReproducir = async () => {
    // en la tabla (Pistas, o una canción hallada y elegida) decide app.js
    if (vistaActual === "lib" && (modoLib === "pistas" || (cancionesVisibles() && posicionesElegidas().length))) return false;
    const a = vistaActual === "lib" && libSel ? porClave.get(libSel) : albumVisto();
    if (!a) return false;
    await reproducirAlbum(a, 0, true);
    return true;
  };

  let htmlPistas = "";
  let discoDe = null;
  const iSonando = (a) => (estadoRepro === "detenido" || !a ? -1 : a.pistas.findIndex((p) => p.id === sonandoId));
  let portadaDe = null;
  let fantasma = null, fantasmaT = 0;
  const marcaAlbum = crearMarcaPista(pintarAhora);
  function pintarAhora() {
    if (vistaActual !== "ahora") return;
    const a = externa ? null : albumVisto();
    $("ah-vacio").hidden = !(!pistas.length && estadoRepro === "detenido");
    $("ah-meta").hidden = $("ah-ficha").hidden = $("ah-portada").hidden = !a && !externa;
    let html = "";
    if (externa) {
      $("ah-artista").textContent = $("artista").textContent;
      $("ah-album").textContent = $("titulo").textContent;
      $("ah-fmt").innerHTML = "";
      html = `<li><button class="trk now" tabindex="-1"><span class="mk">${estadoRepro === "reproduciendo" ? "●" : ">"}</span><span class="t">${esc($("titulo").textContent)}</span></button></li>`;
      if (portadaDe !== "externa") {
        preparando = null;
        portadaDe = "externa";
        ponerPortada(null, $("titulo").textContent);
      }
    } else if (a) {
      $("ah-artista").textContent = a.artista;
      $("ah-album").textContent = a.album;
      const n = a.pistas.length, can = a.muestra && a.muestra.canales;
      // Ficha apilada, una cosa por línea, como el encarte de un CD.
      // Álbum incompleto (solo algunas pistas): la numeración de las etiquetas llega más allá de las que hay. Se
      // conserva el número real de cada pista y la cabecera lo dice, para que «1 pista» y «02» no se contradigan.
      const porDisco = new Map();
      for (const p of a.pistas) if (Number.isFinite(p.numero)) { const d = p.disco || 1, x = porDisco.get(d) || { n: 0, max: 0 }; x.n++; x.max = Math.max(x.max, p.numero); porDisco.set(d, x); }
      const incompleto = [...porDisco.values()].some((x) => x.max > x.n);
      const fmt = `<span${incompleto ? ' title="Faltan pistas: los números de las etiquetas van más allá de las que hay"' : ""}>${n} ${n === 1 ? "pista" : "pistas"}${incompleto ? " · incompleto" : ""}</span><span>${tiempo(a.duracion)}${can === 1 ? " mono" : can === 2 ? " estéreo" : ""}</span>` +
        `<span>${marcaFormato(a.muestra)}</span>${a.mixto ? '<span class="mixto">formatos mixtos</span>' : ""}` +
        // álbum partido por etiquetas distintas: enlace a «Revisar álbumes» con este álbum
        (a.variantes ? '<span><button class="rev-enlace" id="ah-revisar" title="Comparar con MusicBrainz y corregir las etiquetas">Revisar etiquetas…</button></span>' : "");
      if ($("ah-fmt").innerHTML !== fmt) $("ah-fmt").innerHTML = fmt;
      const iSuena = iSonando(a);
      // Álbum de varios discos: un rótulo «Disco N» antes de las pistas de cada uno (como en el libreto).
      const varios = a.variosDiscos;
      const fmtAlbum = formato(a.muestra);
      const pedidaId = marcaAlbum.id;
      html = a.pistas
        .map((p, i) => {
          const sep = varios && (i === 0 || (a.pistas[i - 1].disco || 1) !== (p.disco || 1)) ? `<li class="disco-sep" aria-hidden="true"><span>Disco ${p.disco || 1}</span></li>` : "";
          const ahora = i === iSuena && pedidaId == null;   // al pulsar otra, la marca pasa a ella en el acto
          const oida = escuchadas.has(p.id);
          const pide = !ahora && p.id === pedidaId;   // pulsada: hasta que empieza a sonar
          const mk = ahora ? (estadoRepro === "reproduciendo" ? "●" : ">") : pide ? "…" : oida ? "√" : "-";
          const q = calidadArchivo(p);
          return sep + `<li><button class="trk${ahora ? " now" : pide ? " pide" : oida ? " done" : ""}${!ahora && p.id === fantasma ? " saved" : ""}" data-i="${i}" title="${ahora ? "Suena ahora" : "Clic: reproducir desde aquí"}">` +
            `<span class="mk">${mk}</span><span class="t">${pad(p.numero ?? i + 1)} ${esc(p.titulo)}</span>` +
            // El formato ya está en la ficha del álbum: junto a cada pista solo si el álbum mezcla formatos, y en
            // tono discreto; las pistas que no son del formato principal del álbum se leen un poco más.
            (a.mixto ? `<span class="tf ${q}${formato(p) !== fmtAlbum ? " tf-otro" : ""}" title="${esc(formato(p))} · ${NOMBRE_CALIDAD_ARCHIVO[q]}"><span class="tx">${esc(formato(p))}</span></span>` : "") +
            `<span class="d">${tiempo(p.duracion)}</span></button></li>`;
        })
        .join("");
      if (portadaDe !== a.clave) prepararAlbum(a, { esconder: true });
    }
    pintarOtros(externa ? null : a);
    const firmaDisco = externa ? "externa" : a ? `${a.clave}|${iSonando(a)}` : "";
    // (mientras prepararAlbum espera la carátula, el disco no se toca: lo pinta él, ya con ella)
    if (firmaDisco !== discoDe && !preparando) {
      discoDe = firmaDisco;
      pintarDisco();
    }
    if (html !== htmlPistas) {
      htmlPistas = html;
      $("tracks").innerHTML = html;
      const ahora = $("tracks").querySelector(".trk.now");
      if (ahora) ahora.scrollIntoView({ block: "nearest" });
    }
  }

  $("tracks").addEventListener("click", async (e) => {
    const b = e.target.closest(".trk[data-i]");
    if (!b || externa) return;
    const a = albumVisto(), i = Number(b.dataset.i);
    if (!a?.pistas[i]) return;
    const cancelar = marcaAlbum.marcar(a.pistas[i].id, sonandoId);
    if (!(await reproducirAlbum(a, i))) cancelar?.();
  });
  // Con el preamp automático (o la protección de picos) una pista que aún no se ha medido tarda en empezar: el motor
  // mide antes su pico real. Al pararse el ratón sobre una pista, o al pulsarla, se le pide que la mida ya.
  let medirT = 0, medidaPedida = null;
  function medirAntes(i) {
    const a = externa ? null : albumVisto(), p = a && a.pistas[i];
    if (!p || p.id === medidaPedida || p.id === sonandoId) return;
    medidaPedida = p.id;
    preanalizar(a.pistas, i);
  }
  // Clic derecho en una pista del álbum: lo que se puede hacer con ella (biblioteca.js) y, un nivel más adentro, con el
  // álbum entero.
  $("tracks").addEventListener("contextmenu", (e) => {
    const b = e.target.closest(".trk[data-i]");
    if (!b || externa || !window.abrirMenuPista) return;
    const a = albumVisto(), p = a && a.pistas[Number(b.dataset.i)];
    if (!p) return;
    e.preventDefault();
    const { ver, herramientas, bajas } = window.opcionesDe({ ids: [p.id], nombre: `«${p.titulo}»`, que: "canción" });
    window.abrirMenuPista({ bajo: b.querySelector(".t") }, { tipo: "Canción", nombre: p.titulo, grupos: [
      ver, herramientas, bajas, [{ texto: "Opciones del álbum", submenu: menuAlbum(a) }],
    ] });
  });
  // El menú del clic derecho de un álbum entero (las pistas del álbum y la rejilla).
  function menuAlbum(a) {
    const { ver, herramientas, bajas } = window.opcionesDe({ ids: a.pistas.map((x) => x.id), nombre: `«${a.album}»`, que: "álbum" });
    return { tipo: "Álbum", nombre: a.album, grupos: [ver, herramientas, bajas] };
  }
  $("tracks").addEventListener("pointerover", (e) => {
    const b = e.target.closest(".trk[data-i]");
    clearTimeout(medirT);
    if (b) medirT = setTimeout(() => medirAntes(Number(b.dataset.i)), ANTICIPO_MEDICION_MS);
  });
  $("tracks").addEventListener("pointerdown", (e) => {
    const b = e.target.closest(".trk[data-i]");
    if (!b) return;
    clearTimeout(medirT);
    medirAntes(Number(b.dataset.i));
  });
  $("ah-primera").addEventListener("click", () => $("btn-primera").click());
  // Clic en el título del visor, o en el álbum y «Pista n de m» de debajo: vuelve a la vista del álbum que suena.
  function verAlbumQueSuena() {
    if (sonandoId == null && !externa) return;
    const clave = sonandoId != null ? claveDePista.get(sonandoId) : null;
    if (clave) claveVista = clave;
    vista("ahora");
    pintarAhora();
    const t = $("tracks").querySelector(".trk.now");
    if (t) t.scrollIntoView({ block: "nearest" });
  }
  $("nowTitle").addEventListener("click", verAlbumQueSuena);
  $("nowAlbum").addEventListener("click", verAlbumQueSuena);
  // Clic en el artista del visor: la biblioteca, en álbumes, con solo los discos de ese artista.
  $("nowArtista").addEventListener("click", () => {
    if (!visor.artistaLib) return;
    vista("lib");
    if (modoLib !== "albumes") $("lib-albumes").click();
    window.ponerFiltroLib({ tipo: "artista", valor: visor.artistaLib });
  });

  // ---------- portada: nítida en el cuadrito, tenue sobre el disco, y de ella sale el color ----------

  const lienzoPortada = $("cover");
  const gPortada = lienzoPortada.getContext("2d", { willReadFrequently: true });
  // Para medir el tono de la portada de otro álbum (el que suena) sin tocar la de la pantalla.
  const lienzoOtraPortada = document.createElement("canvas");
  lienzoOtraPortada.width = lienzoOtraPortada.height = lienzoPortada.width;
  const gOtraPortada = lienzoOtraPortada.getContext("2d", { willReadFrequently: true });
  let portadaReal = false;
  let claveEnLienzo = null;   // el álbum cuya portada (o trama) hay en #cover

  function sinPortada(clave) {
    tramaPortada(gPortada, lienzoPortada.width, clave);
    portadaReal = false;
    portadaEnDisco(null);
  }
  // Sin carátula: una trama del color del álbum (cuadros de 4 px, a la escala de antes).
  function tramaPortada(g, n, clave) {
    const h = hashTexto(clave) % GRADOS_VUELTA, t = TESELAS[hashTexto(clave + "t") % TESELAS.length], k = Math.max(1, Math.round(n / TRAMA_CUADROS_POR_LADO));
    const bitAlto = 1 << (LADO_TESELA - 1);
    g.fillStyle = "#000";
    g.fillRect(0, 0, n, n);
    g.fillStyle = `hsl(${h} ${TRAMA_SATURACION}% ${TRAMA_LUZ}%)`;
    for (let y = 0; y < n / k; y++) for (let x = 0; x < n / k; x++) if (t[y % LADO_TESELA] & (bitAlto >> (x % LADO_TESELA))) g.fillRect(x * k, y * k, k, k);
  }
  // La carátula impresa en la etiqueta del vinilo: se guarda su luminosidad (256×256, con los niveles
  // estirados) y pintarDisco la imprime en trama de puntos con los colores de la interfaz, deslavada.
  let lumPortada = null;
  function portadaEnDisco(img) {
    lumPortada = null;
    if (img) {
      const n = LUMINANCIA_LADO_PX, c = document.createElement("canvas");
      c.width = c.height = n;
      const g = c.getContext("2d", { willReadFrequently: true });
      recortarCuadrado(g, img, n);
      const d = g.getImageData(0, 0, n, n).data, L = new Float32Array(n * n), hist = new Uint32Array(CANAL_MAX + 1);
      for (let i = 0; i < n * n; i++) {
        const o = i * CANALES_RGBA;
        const v = LUMINANCIA_PESO.r * d[o] + LUMINANCIA_PESO.g * d[o + 1] + LUMINANCIA_PESO.b * d[o + 2];
        L[i] = v;
        hist[v | 0]++;
      }
      // niveles: del 2 % al 98 %, para que una portada apagada también se lea
      let acc = 0, lo = 0, hi = CANAL_MAX;
      for (let k = 0; k < hist.length; k++) { acc += hist[k]; if (acc < n * n * NIVEL_BAJO) lo = k; if (acc < n * n * NIVEL_ALTO) hi = k; }
      const ganancia = 1 / Math.max(RANGO_NIVELES_MIN, hi - lo);
      for (let i = 0; i < n * n; i++) L[i] = Math.min(1, Math.max(0, (L[i] - lo) * ganancia));
      lumPortada = { n, L };
    }
    if (modoColor !== "portada") pintarDisco();
  }

  function dibujarImagen(g, img, n) {
    g.imageSmoothingEnabled = true;
    g.imageSmoothingQuality = "high";
    g.clearRect(0, 0, n, n);
    g.drawImage(img, 0, 0, n, n);
  }
  // La portada de un álbum es la de su primera pista. La del álbum abierto conserva la proporción:
  // portadaEnDisco recorta el cuadrado del centro.
  const idPortada = (a) => a.pistas[0].id;
  const imagenPortada = (a) => portadas.imagen(idPortada(a));
  // El disco, escondido mientras se prepara el de otro álbum: sale al acabar su pintado (pintarDiscoAhora).
  const cajaDisco = $("artbox");
  let discoEspera = false;
  function esconderDisco() {
    discoEspera = true;
    cajaDisco.classList.remove("disco-entra");
    cajaDisco.classList.add("disco-espera");
  }
  function mostrarDisco() {
    if (!discoEspera) return;
    discoEspera = false;
    cajaDisco.classList.remove("disco-espera");
    if (still) return;
    cajaDisco.classList.add("disco-entra");
    $("disc").addEventListener("animationend", () => cajaDisco.classList.remove("disco-entra"), { once: true });
  }
  // Antes de enseñar otro álbum: su carátula, su color y su disco ya puestos, para no ver nunca el disco del anterior
  // ni el cambio delante. Quien abre el álbum espera como mucho ESPERA_PORTADA_MS: si tarda más, el álbum se enseña sin
  // disco y el disco sale entero (encendiéndose) cuando está. Con `esconder` (el álbum ya está en pantalla, p. ej. al
  // pasar solo al siguiente álbum), el disco se esconde desde el principio.
  let preparando = null;
  function prepararAlbum(a, { esconder = false } = {}) {
    if (!a || externa) return Promise.resolve();
    if (portadaDe === a.clave) return preparando?.lista ?? Promise.resolve();
    const clave = a.clave;
    portadaDe = clave;
    // Dos aperturas del mismo título pueden pertenecer a escaneos distintos.
    const carga = {};
    preparando = carga;
    // si ya se esperaba el disco de otro, ahora se espera este
    if (esconder || discoEspera) esconderDisco();
    const hecho = (async () => {
      const img = await imagenPortada(a).catch(() => null);
      if (preparando !== carga || porClave.get(clave) !== a) return;
      ponerPortada(img, clave, false);
      discoDe = `${clave}|${iSonando(a)}`;
      cancelAnimationFrame(discoPedido);
      discoPedido = 0;
      preparando = null;   // desde aquí, cualquier pintado ya es el de este álbum
      await pintarDiscoConRespaldo();
    })();
    let temporizador;
    const limite = new Promise((listo) => {
      temporizador = setTimeout(() => {
        if (preparando === carga) esconderDisco();
        listo();
      }, ESPERA_PORTADA_MS);
    });
    carga.lista = Promise.race([hecho, limite]).finally(() => clearTimeout(temporizador));
    return carga.lista;
  }
  // La carátula (o, sin ella, la trama del álbum) en el cuadrito y en el disco; con «color de la portada», de ella
  // sale el acento.
  function ponerPortada(img, clave, animado = true) {
    if (img) {
      dibujarImagen(gPortada, img, lienzoPortada.width);
      portadaReal = true;
      portadaEnDisco(img);
    } else sinPortada(clave);
    claveEnLienzo = clave;
    portadaEnCarta(img, clave);
    if (modoColor === "portada") aplicarColor(animado);
  }

  // ---------- la portada bajo el artista y en grande ----------
  // Bajo el artista, la portada del disco que se ve (sin carátula, su trama); al pulsarla, en grande: primero la
  // imagen que ya está en memoria y, en cuanto llega, la original a su tamaño.
  const lienzoCarta = $("ah-portada-lienzo"), gCarta = lienzoCarta.getContext("2d");
  let cartaImg = null, cartaClave = null;
  function recortarCuadrado(g, img, n) {
    const w = img.naturalWidth || img.width, h = img.naturalHeight || img.height, l = Math.min(w, h);
    g.imageSmoothingEnabled = true;
    g.imageSmoothingQuality = "high";
    g.clearRect(0, 0, n, n);
    g.drawImage(img, (w - l) / 2, (h - l) / 2, l, l, 0, 0, n, n);
  }
  function portadaEnCarta(img, clave) {
    cartaImg = img;
    cartaClave = clave;
    if (img) recortarCuadrado(gCarta, img, lienzoCarta.width);
    else tramaPortada(gCarta, lienzoCarta.width, String(clave || ""));
    const b = $("ah-portada");
    b.disabled = !img;
    b.title = img ? "Ver la portada en grande" : "Sin portada";
    // cada disco nuevo se enciende
    b.classList.remove("entra");
    void b.offsetWidth;
    b.classList.add("entra");
  }
  const dlgPortada = $("dialogo-portada"), lienzoGrande = $("portada-grande-lienzo");
  let originalGrande = null;
  function pintarGrande(img) {
    const w = img.naturalWidth || img.width, h = img.naturalHeight || img.height;
    const escala = Math.min(innerWidth * PORTADA_GRANDE_MARGEN / w, innerHeight * PORTADA_GRANDE_MARGEN / h);
    const dpr = window.devicePixelRatio || 1;
    lienzoGrande.width = Math.round(w * escala * dpr);
    lienzoGrande.height = Math.round(h * escala * dpr);
    lienzoGrande.style.width = `${Math.round(w * escala)}px`;
    lienzoGrande.style.height = `${Math.round(h * escala)}px`;
    const g = lienzoGrande.getContext("2d");
    g.imageSmoothingEnabled = true;
    g.imageSmoothingQuality = "high";
    g.drawImage(img, 0, 0, lienzoGrande.width, lienzoGrande.height);
  }
  async function abrirPortadaGrande() {
    if (!cartaImg) return;
    const clave = cartaClave, a = porClave.get(clave);
    $("portada-grande-album").textContent = $("ah-album").textContent;
    $("portada-grande-artista").textContent = $("ah-artista").textContent;
    pintarGrande(cartaImg);
    dlgPortada.showModal();
    if (!a) return;
    const img = await portadas.original(idPortada(a));
    if (!img || !dlgPortada.open || cartaClave !== clave) { if (img && img.close) img.close(); return; }
    originalGrande = img;
    pintarGrande(img);
  }
  $("ah-portada").addEventListener("click", abrirPortadaGrande);
  dlgPortada.addEventListener("click", () => dlgPortada.close());
  dlgPortada.addEventListener("close", () => {
    if (originalGrande && originalGrande.close) originalGrande.close();
    originalGrande = null;
    lienzoGrande.width = lienzoGrande.height = 1;
  });

  // ================================================================ biblioteca

  let modoLib = "albumes";
  let libSel = null;
  let listaPendiente = true;

  // ---------- dónde estabas en la rejilla ----------
  // La referencia es el disco que estabas mirando y a cuántas filas del borde de arriba quedaba: {clave, fila}, o
  // null arriba del todo. Se toma al desplazarte o al moverte con el teclado, nunca cuando el programa mueve la rejilla
  // (rehacerla, cambiar el tamaño, volver de un álbum), así que no se va corriendo. Con ella se coloca la rejilla al
  // volver de un álbum, al abrir el programa (se guarda en las preferencias), al cambiar el tamaño de la ventana y al
  // rehacer la lista (un escaneo que añade álbumes, otro orden, etiquetas corregidas).
  let referencia = prefs.posicionBiblioteca && prefs.posicionBiblioteca.clave != null ? prefs.posicionBiblioteca : null;
  let hayPosicion = "posicionBiblioteca" in prefs;   // false: nunca se abrió la biblioteca
  let pedirColocar = true;      // colocar la rejilla en la referencia en la próxima medida
  let rejillaOculta = true;     // la rejilla dejó de verse (otra vista o la tabla de pistas)
  let ajusteHasta = 0;          // hasta cuándo los desplazamientos son del programa
  let guardarPosT = 0;
  let tamanoMedido = "";        // ancho×alto de la rejilla en la última medida
  let posicionDe = new Map();   // clave → posición en listaRejilla
  // La búsqueda: al empezar se guarda dónde estabas y desde qué elemento; al terminar se vuelve allí.
  let busquedaPrevia = "", antesDeBuscar = null, focoAlTerminar = null, origenFoco = null;
  let focoRehecho = null;       // clave del disco que tenía el foco cuando se rehízo la lista

  function modo(m, quieto) {
    if (m !== "albumes" && abriendo) cancelarApertura();
    modoLib = m;
    $("lib-albumes").setAttribute("aria-pressed", String(m === "albumes"));
    $("lib-pistas").setAttribute("aria-pressed", String(m === "pistas"));
    // Los álbumes son los de toda la biblioteca: una lista se ve en pistas.
    if (m === "albumes" && listaActual && !quieto) {
      $("vista").value = "";
      $("vista").dispatchEvent(new Event("change"));
    }
    // la tabla cambia de contenido: con los álbumes, las canciones de la búsqueda; en Pistas, todas las que pasan
    dibujarTabla();
  }
  $("lib-albumes").addEventListener("click", () => modo("albumes"));
  $("lib-pistas").addEventListener("click", () => modo("pistas"));
  window.consolaVerPistas = () => {
    if (modoLib !== "pistas") modo("pistas", true);
  };

  // Con los álbumes, la tabla de pistas solo sale con las canciones que nombra la búsqueda (debajo de los discos, o
  // sola si ningún disco coincide).
  window.tablaVisible = () => vistaActual === "lib" && (modoLib === "pistas" || cancionesVisibles());
  const cancionesVisibles = () => modoLib === "albumes" && halladas.length > 0;
  window.cancionesHalladas = () => (cancionesVisibles() ? halladas : null);
  function pintarBiblioteca() {
    const hay = pistas.length > 0;
    if (vistaActual === "lib" && modoLib === "albumes" && hay) {
      agrupar();
      if (listaPendiente) filtrarAlbumes();
    }
    // Buscando una canción sin ningún disco que coincida, solo las canciones; con discos y canciones, mitad y mitad.
    const soloCanciones = cancionesVisibles() && !listaRejilla.length;
    $("albumes").hidden = modoLib !== "albumes" || !hay || soloCanciones;
    $("tabla-caja").hidden = !(modoLib === "pistas" || cancionesVisibles()) || !hay;
    $("lib").classList.toggle("con-canciones", cancionesVisibles() && !soloCanciones);
    if (vistaActual !== "lib" || modoLib !== "albumes" || !hay || soloCanciones) rejillaOculta = true;
    else if (rejillaOculta) { rejillaOculta = false; pedirColocar = true; }
    if (vistaActual !== "lib") return;
    if (modoLib === "pistas" || soloCanciones) {
      window.pintarTablaSiFalta();
      cuentaActual = { n: visibles.length, total: pistas.length, unidad: "pistas" };
      $("lib-cuenta").textContent = `${visibles.length} ${visibles.length === 1 ? "pista" : "pistas"}`;
      return;
    }
    if (cancionesVisibles()) window.pintarTablaSiFalta();
    const n = listaRejilla.length;
    cuentaActual = { n, total: albumes.length, unidad: "álbumes" };
    $("lib-cuenta").textContent = `${n} ${n === 1 ? "álbum" : "álbumes"}`;
    medirRejilla();
  }

  // Los discos que pasan el filtro y la búsqueda y, aparte, las canciones que la búsqueda nombra por su título
  // (formatos.js `discoNombrado`, `cancionNombrada`), en el orden de la rejilla.
  let halladas = [], filtradosMapa = [];
  function filtrarAlbumes() {
    // Ordenar solo si cambian los datos o la preferencia. El filtrado conserva el orden.
    if (ordenAlbumes !== ordenLib) {
      todosEnOrden = [...albumes].sort((a, b) => compararOrden(a.artista, a.album, b.artista, b.album));
      ordenAlbumes = ordenLib;
    }
    const palabras = palabrasBusqueda($("buscar").value);
    const filtros = palabras.length ? lecturaBusqueda(palabras) : [];
    const pasan = filtroLib || formatoLib || palabras.length ? todosEnOrden.filter(albumPasa) : todosEnOrden;
    listaRejilla = palabras.length ? pasan.filter((a) => a.pistas.some((p) => discoNombrado(p, palabras, filtros))) : pasan;
    const antes = halladas, conCanciones = [];
    halladas = [];
    if (palabras.length) {
      for (const a of pasan) {
        const suyas = a.pistas.filter((p) => cancionNombrada(p, palabras, filtros) && window.pasaFiltroLib(p));
        if (!suyas.length) continue;
        halladas.push(...suyas);
        conCanciones.push(a);
      }
    }
    // el mapa de arriba marca los discos de la rejilla o, si solo hay canciones, los discos donde están (en el orden de
    // la colección, como lo pinta el mapa)
    filtradosMapa = listaRejilla.length || !halladas.length ? listaRejilla : conCanciones;
    // buscando, lo más parecido primero: discos por su nombre o su artista, canciones por su título
    const deTexto = palabras.filter((_, i) => !filtros[i]);
    if (deTexto.length) {
      listaRejilla = porParecido(listaRejilla, (a) => Math.max(parecido(a.album, deTexto), parecido(a.artista, deTexto)));
      halladas = porParecido(halladas, (p) => parecido(p.titulo, deTexto));
    }
    posicionDe = new Map();
    listaRejilla.forEach((a, i) => posicionDe.set(a.clave, i));
    listaPendiente = false;
    // otra búsqueda: las canciones, desde arriba
    if (seguirBusqueda() || halladas.length !== antes.length) $("tabla-caja").scrollTop = 0;
    retirarBotones();
    contenedor.dispatchEvent(new Event("coleccion"));
  }

  // Mantener una ventana de filas. El relleno representa la parte sin botones
  // para que la barra de desplazamiento conserve el tamaño de la colección.
  const contenedor = $("albumes");
  const rejilla = $("rejilla");
  let listaRejilla = [];
  // Para la barra de arriba: toda la biblioteca en el orden de la rejilla, los que pasan el filtro y la cuenta.
  let todosEnOrden = [], ordenAlbumes = null, cuentaActual = null;
  let columnas = 1, pasoFila = 0, desdeFila = -1, hastaFila = -1;

  // Los botones se rehacen: el disco que tenía el foco lo recupera en la próxima medida, y lo que el navegador
  // recorte del desplazamiento al vaciar la rejilla no cuenta como tuyo.
  const claveDeBoton = new WeakMap();
  function retirarBotones() {
    const enfocado = document.activeElement && document.activeElement.closest && document.activeElement.closest("#rejilla .alb");
    if (enfocado) focoRehecho = albumDeBoton(enfocado);
    ajusteHasta = performance.now() + GUARDA_AJUSTE_MS;
    pedirColocar = true;
    rejilla.replaceChildren();
    desdeFila = hastaFila = -1;
  }

  function botonAlbum(pos) {
    const a = listaRejilla[pos];
    const b = document.createElement("button");
    b.className = "alb";
    b.dataset.k = a.k;
    b.dataset.pos = pos;
    claveDeBoton.set(b, a.clave);
    b.setAttribute("role", "listitem");
    b.setAttribute("aria-posinset", pos + 1);
    b.setAttribute("aria-setsize", listaRejilla.length);
    b.title = `${a.album}${a.artista ? " · " + a.artista : ""}. Clic o Intro: abrir (Esc vuelve)`;
    b.innerHTML = `<canvas width="${LIENZO_VACIO_PX}" height="${LIENZO_VACIO_PX}"></canvas><span class="tapa" aria-hidden="true">${ESQUINAS}</span>` +
      `<span class="t">${esc(a.album)}</span><span class="a">${esc(a.artista) || "&nbsp;"}</span>${marcaFormato(a.muestra)}`;
    pintarMini(b.firstChild, a);
    return b;
  }

  function marcarAlbumes() {
    const suena = estadoRepro !== "detenido" ? claveDePista.get(sonandoId) : null;
    for (const b of rejilla.children) {
      const a = listaRejilla[Number(b.dataset.pos)];
      b.classList.toggle("now", a.clave === suena);
      b.classList.toggle("sel", a.clave === libSel);
    }
  }

  // Con canciones debajo (búsqueda), las portadas encogen hasta que una fila entera de discos quepa en su mitad del
  // visor, sin bajar de LADO_DISCO_MIN_EM (o, si la ventana es muy baja, de lo que deja FRACCION_DISCOS_MAX, con
  // LADO_DISCO_SUELO_EM de suelo); si la fila no cabe en la mitad, los discos crecen hasta ella y las canciones se
  // quedan con el resto. Solo depende del alto del visor y del texto bajo la portada (no de las columnas), así que
  // volver a medir da lo mismo y no hay bucle con el ResizeObserver.
  const propiedadesLado = { lado: "--lado-disco", alto: "--alto-fila-discos" };
  function ponerPropiedad(nombre, valor) {
    if (valor == null) contenedor.style.removeProperty(nombre);
    else if (contenedor.style.getPropertyValue(nombre) !== valor) contenedor.style.setProperty(nombre, valor);
  }
  function ajustarLadoDisco() {
    const lib = $("lib"), b = rejilla.firstChild;
    if (!lib.classList.contains("con-canciones") || !b) {
      ponerPropiedad(propiedadesLado.lado, null);
      ponerPropiedad(propiedadesLado.alto, null);
      return;
    }
    const portada = b.querySelector("canvas").getBoundingClientRect().height;
    const texto = b.getBoundingClientRect().height - portada;
    const e = getComputedStyle(contenedor), relleno = parseFloat(e.paddingTop) + parseFloat(e.paddingBottom);
    const alto = lib.clientHeight - parseFloat(getComputedStyle(lib).rowGap), em = parseFloat(e.fontSize);
    const enMitad = Math.floor(alto / 2 - relleno - texto);
    const tope = Math.floor(alto * FRACCION_DISCOS_MAX - relleno - texto);
    const lado = Math.max(LADO_DISCO_SUELO_EM * em, enMitad, Math.min(LADO_DISCO_MIN_EM * em, tope));
    ponerPropiedad(propiedadesLado.lado, `${lado}px`);
    ponerPropiedad(propiedadesLado.alto, `${Math.ceil(lado + texto + relleno)}px`);
  }

  function medirRejilla() {
    if (!contenedor.clientWidth) return;
    if (!listaRejilla.length) {
      portadas.pedirEnOrden([]);
      rejilla.style.paddingBlock = "0px";
      bordesAlbumes();
      return;
    }
    const estilo = getComputedStyle(rejilla);
    if (!rejilla.firstChild) rejilla.append(botonAlbum(0));
    ajustarLadoDisco();
    const nuevas = Math.max(1, estilo.gridTemplateColumns.split(" ").length);
    const paso = rejilla.firstChild.getBoundingClientRect().height + parseFloat(estilo.rowGap);
    if (!paso) return;
    if (paso !== pasoFila || nuevas !== columnas) {
      // Otro tamaño: el disco que mirabas sigue en la misma fila de la pantalla aunque cambien las columnas.
      columnas = nuevas;
      pasoFila = paso;
      desdeFila = -1;
      pedirColocar = true;
    }
    tamanoMedido = tamanoRejilla();
    if (pedirColocar) colocarEnReferencia();
    pintarFilas(contenedor.scrollTop);
    if (focoRehecho != null) {
      const b = irAlbum(posicionDe.get(focoRehecho) ?? -1);
      focoRehecho = null;
      if (b) b.focus({ preventScroll: true });
    }
    marcarAlbumes();
    bordesAlbumes();
    esperarQuietud();
  }

  function pintarFilas(top) {
    if (!pasoFila || !listaRejilla.length || !contenedor.clientHeight) return;
    const total = Math.ceil(listaRejilla.length / columnas);
    const visibles = Math.ceil(contenedor.clientHeight / pasoFila) + 1;
    const primera = Math.max(0, Math.min(Math.floor(top / pasoFila), total - visibles));
    const desde = Math.max(0, primera - FILAS_EXTRA);
    const hasta = Math.min(total, primera + visibles + FILAS_EXTRA);
    if (desde === desdeFila && hasta === hastaFila) return;
    desdeFila = desde;
    hastaFila = hasta;
    const inicio = desde * columnas, fin = Math.min(listaRejilla.length, hasta * columnas);
    for (const b of [...rejilla.children]) {
      const pos = Number(b.dataset.pos);
      if (pos < inicio || pos >= fin) b.remove();
    }
    for (let pos = inicio; pos < fin; pos++) {
      const actual = rejilla.children[pos - inicio];
      if (Number(actual?.dataset.pos) !== pos) rejilla.insertBefore(botonAlbum(pos), actual || null);
    }
    rejilla.style.paddingBlock = `${desde * pasoFila}px ${(total - hasta) * pasoFila}px`;
    marcarAlbumes();
    pedirMiniaturas(false);
  }

  function irAlbum(pos, alInicio = false) {
    if (!pasoFila || !listaRejilla[pos]) return;
    const top = Math.floor(pos / columnas) * pasoFila;
    const alto = contenedor.clientHeight;
    if (alInicio || top < contenedor.scrollTop) contenedor.scrollTop = top;
    else if (top + pasoFila > contenedor.scrollTop + alto) contenedor.scrollTop = top + pasoFila - alto;
    pintarFilas(contenedor.scrollTop);
    return rejilla.querySelector(`[data-pos="${pos}"]`);
  }
  window.albumesOrdenados = () => listaRejilla;
  window.posicionAlbum = (clave) => posicionDe.get(clave);
  window.irAlbum = irAlbum;

  const seVeAlgo = (pos) => {
    const y = filaDe(pos) * pasoFila - contenedor.scrollTop;
    return y + pasoFila > 0 && y < contenedor.clientHeight;
  };
  const tamanoRejilla = () => `${contenedor.clientWidth}×${contenedor.clientHeight}`;
  const albumDeBoton = (b) => claveDeBoton.get(b) ?? null;
  const filaDe = (pos) => Math.floor(pos / columnas);

  // El disco que estás mirando: el que tiene el foco o el elegido, si se ven; si no, el del centro de la rejilla.
  function tomarReferencia() {
    if (!pasoFila || !listaRejilla.length || !contenedor.clientHeight) return;
    // Con un tamaño aún sin medir, el desplazamiento es el recorte del navegador al cambiar la ventana, no tuyo.
    if (tamanoRejilla() !== tamanoMedido) return;
    const top = contenedor.scrollTop, alto = contenedor.clientHeight;
    hayPosicion = true;
    if (top < UMBRAL_BORDE_PX) referencia = null;
    else {
      // que se vea al menos la mitad del disco
      const margen = pasoFila * (1 - FRACCION_VISIBLE_MIN);
      const seVe = (pos) => pos != null && pos >= 0 && filaDe(pos) * pasoFila >= top - margen && (filaDe(pos) + 1) * pasoFila <= top + alto + margen;
      const foco = document.activeElement && document.activeElement.closest && document.activeElement.closest("#rejilla .alb");
      let pos = foco ? Number(foco.dataset.pos) : -1;
      if (!seVe(pos)) pos = libSel != null ? posicionDe.get(libSel) : -1;
      if (!seVe(pos)) pos = Math.min(listaRejilla.length - 1, Math.floor((top + alto / 2) / pasoFila) * columnas);
      referencia = { clave: listaRejilla[pos].clave, fila: (filaDe(pos) * pasoFila - top) / pasoFila };
    }
    clearTimeout(guardarPosT);
    guardarPosT = setTimeout(guardarPosicion, GUARDAR_POSICION_MS);
  }
  // En las preferencias; buscando, la de antes de buscar (la búsqueda no se recuerda al reabrir).
  function guardarPosicion() {
    clearTimeout(guardarPosT);
    if (!hayPosicion) return;
    prefs.posicionBiblioteca = antesDeBuscar ? antesDeBuscar.referencia : referencia;
    guardarPrefs();
  }
  addEventListener("pagehide", guardarPosicion);

  // Mover la rejilla sin que cuente como desplazamiento tuyo.
  function desplazarSinMirar(top) {
    ajusteHasta = performance.now() + GUARDA_AJUSTE_MS;
    pintarFilas(top);
    contenedor.scrollTop = top;
  }
  function colocarEnReferencia() {
    if (!pasoFila || !listaRejilla.length || !contenedor.clientHeight) return;
    pedirColocar = false;
    if (!referencia) return desplazarSinMirar(0);
    const pos = posicionDe.get(referencia.clave);
    if (pos == null) return;   // ese disco ya no está (o aún no ha cargado): la rejilla se queda donde está
    // si la ventana encogió y a esa altura el disco quedaría tapado, lo más abajo en que aún se ve más de la mitad
    const filaMax = Math.max(0, (contenedor.clientHeight - pasoFila * FRACCION_VISIBLE_MIN) / pasoFila);
    desplazarSinMirar((filaDe(pos) - Math.min(referencia.fila, filaMax)) * pasoFila);
  }

  // Búsqueda (lo escrito y el sello del formato): al empezar, se apunta dónde estabas; mientras cambia, resultados
  // desde arriba; al vaciarla, la rejilla vuelve a aquel sitio y Esc o «Esc ✕» devuelven el foco (devolverFoco).
  // Devuelve si la búsqueda cambió.
  function seguirBusqueda() {
    const ahora = `${$("buscar").value.trim()}\u0000${formatoLib || ""}`;
    if (ahora === busquedaPrevia) return false;
    const antes = busquedaPrevia;
    busquedaPrevia = ahora;
    if (ahora === "\u0000") {
      if (!antesDeBuscar) return true;
      referencia = antesDeBuscar.referencia;
      focoAlTerminar = antesDeBuscar.foco || { clave: libSel };
      antesDeBuscar = null;
      return true;
    }
    if (antes === "" || antes === "\u0000") { antesDeBuscar = { referencia, foco: origenFoco }; focoAlTerminar = null; }
    referencia = null;
    return true;
  }
  // Desde dónde se llegó al campo: el botón de un disco (por su clave: los botones se rehacen) u otro elemento.
  $("buscar").addEventListener("focus", (e) => {
    const de = e.relatedTarget;
    const alb = de && de.closest && de.closest("#rejilla .alb");
    origenFoco = alb ? { clave: albumDeBoton(alb) } : de && de !== document.body ? { el: de } : null;
  });
  function devolverFoco() {
    const f = focoAlTerminar;
    focoAlTerminar = null;
    if (!f || vistaActual !== "lib") return;
    const el = f.clave != null ? (modoLib === "albumes" ? irAlbum(posicionDe.get(f.clave) ?? -1) : null)
      : f.el && f.el.isConnected && f.el.checkVisibility() ? f.el : null;
    if (el) el.focus({ preventScroll: true });
  }
  // Esc y «Esc ✕» terminan la búsqueda (consola.js y barra-sup.js).
  window.terminarBusqueda = devolverFoco;
  // {n, total, unidad}: cuántos álbumes (o pistas) se ven de cuántos hay. La pinta barra-sup.js.
  window.cuentaLib = () => cuentaActual;
  // Lo que pinta el mapa de la barra de arriba (mapa.js), que se repinta con los eventos «coleccion», «scroll» y
  // «suena» del contenedor de la rejilla: toda la biblioteca en el orden de la rejilla, cuáles pasan el filtro, los
  // que se ven ahora (solo con la rejilla de álbumes a la vista) y la clave del que suena.
  window.mapaBiblioteca = () => {
    const vistos = [];
    // (buscando, la rejilla va por parecido, no en el orden del mapa: no se marca qué se ve)
    if (vistaActual === "lib" && modoLib === "albumes" && pasoFila && listaRejilla.length && !contenedor.hidden && filtradosMapa === listaRejilla) {
      const desde = Math.floor(contenedor.scrollTop / pasoFila) * columnas;
      const hasta = Math.min(listaRejilla.length, Math.ceil((contenedor.scrollTop + contenedor.clientHeight) / pasoFila) * columnas);
      vistos.push(...listaRejilla.slice(desde, hasta));
    }
    return { todos: todosEnOrden, filtrados: filtradosMapa, vistos, suena: suenaEnRejilla ?? null };
  };
  // El color de un álbum en el mapa mientras no se conoce el de su portada: el de su trama (la de la rejilla).
  window.colorTramaAlbum = (a) => `hsl(${hashTexto(a.clave) % GRADOS_VUELTA} ${TRAMA_SATURACION}% ${TRAMA_LUZ}%)`;
  window.idPortadaAlbum = (a) => idPortada(a);
  // El desvanecido tiene altura fija. Cambiarlo en cada píxel invalidaba
  // el estilo de todas las carátulas y hacía parpadear la última fila.
  function bordesAlbumes() {
    const top = contenedor.scrollTop;
    const restante = contenedor.scrollHeight - contenedor.clientHeight - top;
    contenedor.classList.toggle("corta-arriba", top > UMBRAL_BORDE_PX);
    contenedor.classList.toggle("corta-abajo", restante > UMBRAL_BORDE_PX);
  }
  let bordesPedidos = 0;
  contenedor.addEventListener("scroll", () => {
    desplazando = true;
    esperarQuietud();
    if (bordesPedidos) return;
    bordesPedidos = requestAnimationFrame(() => {
      bordesPedidos = 0;
      const top = contenedor.scrollTop;
      if (top !== ultimoTop) bajando = top > ultimoTop;
      ultimoTop = top;
      bordesAlbumes();
      pintarFilas(top);
      if (performance.now() >= ajusteHasta) tomarReferencia();
    });
  }, { passive: true });
  // moverse con el teclado (o con Tab) también cambia el disco que miras
  rejilla.addEventListener("focusin", () => { if (performance.now() >= ajusteHasta) tomarReferencia(); });
  new ResizeObserver(medirRejilla).observe(contenedor);

  // ---------- miniaturas de la rejilla ----------
  // Se dibujan solo desde memoria (dibujar un ImageBitmap ya reducido no cuesta casi nada), así que desplazarse
  // nunca espera a una portada: las que faltan salen en negro y se pintan al llegar. Se piden primero las que se
  // ven; con la rejilla quieta, también las de las próximas pantallas en el sentido en que se iba.
  let bajando = true;
  let ultimoTop = 0;
  let desplazando = false;
  let quietudT = 0;

  // Sin portada, la trama del álbum. Si aún no está en memoria, el lienzo espera en el color de su portada (el que
  // guarda el mapa, si ya se conoce) y al llegar se enciende con un destello breve; lo que ya estaba sale sin animar.
  function pintarMini(lienzo, a) {
    const lista = portadas.pintar(lienzo, idPortada(a), (g, lado) => tramaPortada(g, lado, a.clave));
    if (!lista) {
      lienzo.classList.add("pendiente");
      const color = window.colorPortadaConocido?.(a);
      if (color) lienzo.style.setProperty("--color-portada", color);
    } else if (lienzo.classList.contains("pendiente")) {
      lienzo.classList.remove("pendiente");
      if (!still) {
        lienzo.classList.add("llega");
        lienzo.addEventListener("animationend", () => lienzo.classList.remove("llega"), { once: true });
      }
    }
    return lista;
  }

  // Filas [desde, hasta) de la colección, en el orden dado.
  function albumesDeFilas(desde, hasta, alReves) {
    const inicio = Math.max(0, desde) * columnas, fin = Math.min(listaRejilla.length, Math.max(0, hasta) * columnas);
    const tramo = listaRejilla.slice(inicio, Math.max(inicio, fin));
    return alReves ? tramo.reverse() : tramo;
  }

  // Lo que se ve; con precarga, además lo que viene (lo más cercano antes) y un poco de lo que queda atrás.
  function pedirMiniaturas(conPrecarga) {
    if (vistaActual !== "lib" || modoLib !== "albumes" || !pasoFila || !listaRejilla.length) return;
    const pantalla = Math.ceil(contenedor.clientHeight / pasoFila);
    const primera = Math.floor(contenedor.scrollTop / pasoFila), tras = primera + pantalla + FILAS_CORTADAS;
    const orden = [albumesDeFilas(primera, tras, false)];
    if (conPrecarga) {
      const delante = pantalla * PANTALLAS_PRECARGA_DELANTE, detras = pantalla * PANTALLAS_PRECARGA_DETRAS;
      const abajo = (n) => albumesDeFilas(tras, tras + n, false);
      const arriba = (n) => albumesDeFilas(primera - n, primera, true);
      orden.push(...(bajando ? [abajo(delante), arriba(detras)] : [arriba(delante), abajo(detras)]));
    }
    portadas.pedirEnOrden(orden.flat().map(idPortada));
  }

  portadas.alLlegar((id) => {
    for (const b of rejilla.children) {
      const a = listaRejilla[Number(b.dataset.pos)];
      if (a && idPortada(a) === id) pintarMini(b.firstChild, a);
    }
  });

  // Cada desplazamiento aplaza la precarga: mientras se mueve solo se piden las que se ven.
  function esperarQuietud() {
    clearTimeout(quietudT);
    quietudT = setTimeout(() => {
      desplazando = false;
      pedirMiniaturas(true);
    }, QUIETUD_MS);
  }

  // Clic derecho en una portada: ver su carpeta, los metadatos, la calidad, quitar o eliminar todo el álbum, sin abrirlo.
  rejilla.addEventListener("contextmenu", (e) => {
    const b = e.target.closest(".alb");
    const a = b && albumes[Number(b.dataset.k)];
    if (!a || !window.abrirMenuPista) return;
    e.preventDefault();
    window.abrirMenuPista({ centro: b.querySelector("canvas") }, menuAlbum(a));
  });

  // Al pasar el ratón por un álbum (sin estar desplazándose) se prepara su imagen grande: al abrirlo, el disco sale
  // sin esperar.
  rejilla.addEventListener("pointerover", (e) => {
    // WebView2 puede disparar pointerover al mover la lista bajo un ratón quieto,
    // antes del primer evento scroll. En ese caso la posición ya cambió.
    if (desplazando || contenedor.scrollTop !== ultimoTop) return;
    const b = e.target.closest(".alb");
    const a = b && listaRejilla[Number(b.dataset.pos)];
    if (a) imagenPortada(a).catch(() => {});
  });

  // Bajo el artista, en la columna que quedaba vacía junto a las pistas: sus otros discos de la biblioteca (portada y
  // título; clic = abrir ese álbum). Todos: la columna se desplaza por su cuenta (estilo.css, .col-izq).
  // Con «Otros discos: solo los nombres» (Opciones › Interfaz › Álbum), sin portadas.
  let otrosDe = null;
  let otrosSoloNombres = prefs.otrosSoloNombres === true;
  function pintarOtros(a) {
    const caja = $("ah-otros");
    const firma = a ? `${a.clave}|${albumes.length}|${otrosSoloNombres}` : "";
    if (firma === otrosDe) return;
    otrosDe = firma;
    caja.textContent = "";
    const otros = a && !SIN_ARTISTA.test(a.artista.trim())
      ? (porArtista.get(a.artista) || []).filter((x) => x !== a).sort((x, y) => colacion.compare(x.album, y.album))
      : [];
    if (otros.length) llenarOtros(caja, otros);
    asomarOtros();
  }
  function llenarOtros(caja, otros) {
    caja.classList.toggle("solo-nombres", otrosSoloNombres);
    const t = document.createElement("p");
    t.className = "otros-t";
    t.textContent = "Otros discos";
    caja.append(t);
    for (const x of otros) {
      const b = document.createElement("button");
      b.className = "otro";
      b.dataset.clave = x.clave;
      b.title = `Abrir «${x.album}»`;
      const n = document.createElement("span");
      n.className = "t";
      n.textContent = x.album;
      b.append(n);
      caja.append(b);
      if (otrosSoloNombres) continue;
      const c = portadas.lienzoVacio();
      b.prepend(c);
      if (!pintarMini(c, x)) portadas.miniatura(idPortada(x)).then(() => { if (c.isConnected) pintarMini(c, x); });
    }
  }
  // La columna del artista (portada y otros discos) se desplaza por su cuenta, sin barra: se queda arriba (sticky)
  // con el alto de lo que se ve de las pistas (menos el relleno de arriba y abajo de .trackcol, para que ella sola nunca
  // haga desplazarse a las pistas), que se mide aquí: CSS no sabe el alto visible de .tracks.
  {
    const vista = document.querySelector("#ahora > .tracks");
    const columnaPistas = vista.querySelector(".trackcol");
    const medirVista = () => {
      const v = getComputedStyle(vista), c = getComputedStyle(columnaPistas);
      const rellenos = parseFloat(v.paddingTop) + parseFloat(v.paddingBottom) + parseFloat(c.paddingTop) + parseFloat(c.paddingBottom);
      vista.style.setProperty("--alto-vista", `${Math.max(0, vista.clientHeight - rellenos)}px`);
      asomarOtros();
    };
    new ResizeObserver(medirVista).observe(vista);
    medirVista();
  }
  // Si los otros discos no caben, el primero que queda fuera asoma OTROS_ASOMA de su alto: si asomaba menos, se junta
  // un poco el aire entre discos (sin bajar de OTROS_HUECO_MIN_PX); si ni así, asoma el anterior. Si asomaba más, la
  // columna se acorta lo que sobra. Sin esto, según el alto de la ventana el siguiente quedaba justo fuera o casi
  // entero, y no se notaba que hay más.
  function asomarOtros() {
    const columna = document.querySelector(".carta > .col-izq"), caja = $("ah-otros");
    columna.style.removeProperty("--alto-columna");
    caja.style.removeProperty("--hueco-otros");
    const alto = columna.clientHeight;
    if (columna.scrollHeight <= alto) return;
    const arriba = columna.getBoundingClientRect().top - columna.scrollTop;
    const filas = [...caja.querySelectorAll(".otro")].map((o) => { const r = o.getBoundingClientRect(); return { y: r.top - arriba, alto: r.height }; });
    const k = filas.findIndex((f) => f.y + f.alto > alto);
    if (k < 0) return;
    const asomaPx = (f) => f.alto * OTROS_ASOMA;
    const corte = filas[k], falta = corte.y + asomaPx(corte) - alto;
    if (falta <= 0) return columna.style.setProperty("--alto-columna", `${corte.y + asomaPx(corte)}px`);
    // hasta la fila k hay k + 1 huecos (también el que hay bajo el rótulo «Otros discos»)
    const hueco = parseFloat(getComputedStyle(caja).rowGap), juntado = hueco - falta / (k + 1);
    if (juntado >= OTROS_HUECO_MIN_PX) {
      caja.style.setProperty("--hueco-otros", `${juntado}px`);
      return columna.style.setProperty("--alto-columna", `${corte.y - (hueco - juntado) * (k + 1) + asomaPx(corte)}px`);
    }
    if (k > 0) columna.style.setProperty("--alto-columna", `${filas[k - 1].y + asomaPx(filas[k - 1])}px`);
  }
  $("ah-ficha").addEventListener("click", (e) => {
    if (e.target.closest("#ah-revisar") && window.abrirRevisar) window.abrirRevisar(claveVista || (albumVisto() || {}).clave);
  });
  $("ah-otros").addEventListener("click", async (e) => {
    const b = e.target.closest(".otro");
    if (b) {
      libSel = claveVista = b.dataset.clave;
      await prepararAlbum(porClave.get(claveVista));
      if (claveVista !== b.dataset.clave) return;
      htmlPistas = "";
      pintarAhora();
      $("ah-carta").closest(".tracks").scrollTop = 0;
    }
  });

  function elegirAlbum(b) {
    const a = albumes[Number(b.dataset.k)];
    if (!a) return null;
    libSel = a.clave;
    claveVista = a.clave;
    for (const x of $("albumes").querySelectorAll(".alb.sel")) x.classList.remove("sel");
    b.classList.add("sel");
    tomarReferencia();
    // Se mide ya lo que sonaría primero (preamp automático).
    preanalizar(a.pistas, 0);
    return a;
  }
  // Un clic abre el álbum en la pantalla de reproducción, sin cambiar lo que suena (para
  // escucharlo: clic en una pista, o F5 si no suena nada). Esc vuelve a los álbumes.
  // Se resuelve después de que el navegador pinte el próximo cuadro.
  const trasPintar = () => new Promise((listo) => requestAnimationFrame(() => setTimeout(listo, 0)));
  async function abrirAlbum(b) {
    const a = elegirAlbum(b);
    if (a) await abrirDisco(a, (b.querySelector("canvas") || b).getBoundingClientRect());
  }
  // `desde`: el rectángulo de la portada de la que crece la ventana; `idPista`: la pista que se deja a la vista.
  async function abrirDisco(a, desde, idPista = null) {
    const yo = {};
    abriendo = yo;
    // la ventana del álbum crece ya desde la portada y tapa lo que tarde en prepararse (ventana-album.js)
    const ventana = still ? null : window.ventanaAlbum.abrir(desde, pantallaDelAlbum(), sleeve);
    // Primero se pinta el cuadro con la ventana y luego se prepara el álbum: prepararlo y pintarlo ocupa el hilo unas
    // decenas de ms, y si va antes, el clic no se ve hasta que acaba. El marco crece mientras tanto (lo lleva el compositor).
    if (ventana) {
      await trasPintar();
      if (yo !== abriendo) return;
    }
    await prepararAlbum(a);
    if (yo !== abriendo) return;
    abriendo = null;
    htmlPistas = "";
    vista("ahora");
    const i = idPista == null ? -1 : a.pistas.findIndex((p) => p.id === idPista);
    const t = $("tracks").querySelector(i >= 0 ? `.trk[data-i="${i}"]` : ".trk.now") || $("tracks").querySelector(".trk");
    if (t) t.scrollIntoView({ block: "nearest" });
    if (ventana) ventana.lista();
  }
  // Una pista de la tabla (su portada, o «Ver el álbum» del clic derecho): su álbum, sin cambiar lo que suena; la
  // ventana crece desde `desde` (la portada de la fila).
  window.verAlbumDePista = (id, desde) => {
    agrupar();
    const a = porClave.get(claveDePista.get(id));
    if (!a) return;
    libSel = claveVista = a.clave;
    abrirDisco(a, desde, id);
  };
  $("albumes").addEventListener("click", (e) => {
    const b = e.target.closest(".alb");
    if (b) abrirAlbum(b);
  });
  $("albumes").addEventListener("keydown", (e) => {
    const b = e.target.closest(".alb");
    if (!b) return;
    if (e.key === "Enter") {
      e.preventDefault();
      abrirAlbum(b);
      return;
    }
    // Flechas: moverse por la rejilla.
    const i = Number(b.dataset.pos);
    const ultimo = listaRejilla.length - 1;
    const d = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: columnas, ArrowUp: -columnas, Home: -i, End: ultimo - i }[e.key];
    if (d == null) return;
    e.preventDefault();
    irAlbum(Math.max(0, Math.min(ultimo, i + d)))?.focus({ preventScroll: true });
  });

  // app.js redibuja la tabla al cargar, buscar o abrir una lista.
  window.consolaPistas = () => {
    listaPendiente = true;
    pintarBiblioteca();
    pintarAhora();
  };

  // ================================================================ estado del motor

  // símbolo grabado en la tecla: el surco y, 0,6 px abajo a la derecha, el filo claro que lo hace parecer hundido
  const grabado = (d) => `<path class="luz" transform="translate(.6 .6)" d="${d}"/><path class="surco" d="${d}"/>`;
  const ICO_PLAY = grabado("M3 1h2v1h1v1h1v1h1v1h1v2H8v1H7v1H6v1H5v1H3z");
  const ICO_PAUSA = grabado("M2 2h3v8H2zM7 2h3v8H7z");
  let posBase = 0, posT = 0, durActual = 0;
  // ---- ficha de la señal (barra de abajo)
  // «FLAC 16/44.1» a partir del paso ORIGEN de la ruta (lo que suena sin pista de la biblioteca).
  function origenRuta(r) {
    const d = (r && r.pasos && r.pasos.length && r.pasos[0].detalle) || "";
    const f = (d.split(/[\s·]+/)[0] || "").toUpperCase();
    const k = d.match(/([\d.,]+)\s*kHz/), b = d.match(/(\d+)\s*bits/);
    const fmt = b && k ? `${b[1]}/${+k[1].replace(",", ".")}` : "";
    return [f, fmt].filter(Boolean).join(" ") || "Origen";
  }
  // Lo que toca la señal por el camino (solo lo que se nombra: EQ, A/B, Win (el mezclador), APO, vuelta a DSD) y lo que recibe el
  // DAC: «EQ ›» y «DAC 24/44.1». El remuestreo, la atenuación y el dither no se nombran: se ven en el formato del DAC.
  const PASO_CORTO = { PEQ: "EQ", "A/B": "A/B", MIX: "Win", APO: "APO", DSD: "DSD" };
  function destinoRuta(e, r) {
    const pasos = [];
    for (const x of etapasRuta(e, r)) {
      const c = x.z === "det" && PASO_CORTO[x.c];
      if (c && !pasos.includes(c)) pasos.push(c);
    }
    // En modo sistema la EQ la pone APO: no se nombra dos veces.
    if (pasos.includes("APO") && pasos.includes("EQ")) pasos.splice(pasos.indexOf("EQ"), 1);
    const dac = ((r && r.pasos) || []).find((x) => x.etapa === "DAC");
    const d = (dac && dac.detalle) || "";
    const k = d.match(/([\d.,]+)\s*kHz/), b = d.match(/(\d+)\s*bits/), dsd = d.match(/DSD\s*\d+/i);
    const fmt = dsd ? dsd[0].replace(/\s+/, "").toUpperCase() : b && k ? `${b[1]}/${+k[1].replace(",", ".")}` : "";
    // [lo que toca la señal, lo que recibe el DAC]: lo segundo nunca se recorta
    return [pasos.map((x) => x + " ›").join(" "), fmt ? "DAC " + fmt : "DAC"];
  }
  // Comprobación de BIOS: los puntos guía se llenan, salta la calidad y luego aparece la segunda fila. Al arrancar y
  // cada vez que cambia la calidad o el archivo.
  let claveFichaAntes;
  function comprobarFicha() {
    const sig = $("sigBtn");
    sig.classList.remove("comprueba");
    void sig.offsetWidth; // vuelve a empezar la animación aunque ya estuviera puesta
    sig.classList.add("comprueba");
  }
  $("sigBtn").addEventListener("animationend", (ev) => { if (ev.animationName === "bios-tarde") $("sigBtn").classList.remove("comprueba"); });
  comprobarFicha();

  // ---------------------------------------------------------------- consignas en el visor
  // `consigna`: la que se ve ahora (con el título que tapaba) o null; `visor`: lo que suena, para devolverlo.
  let consigna = null, consignaAntes = -1, quietoDesde = 0, minutosTirados = 0;
  const SUB_VACIO = Object.freeze({ artista: "", album: "" });
  const visor = { titulo: "", sub: SUB_VACIO, artistaLib: "" };
  // La línea de debajo son dos botones: el artista y el álbum con el lugar en él («Pista n de m», «Disco n»).
  function ponerSub(sub) {
    for (const [id, texto] of [["nowArtista", sub.artista], ["nowAlbum", sub.album]]) if ($(id).dataset.texto !== texto) descifrar($(id), texto);
  }
  function ponerVisor(titulo, sub) {
    if ($("nowTitle").dataset.texto !== titulo) teclear($("nowTitle"), titulo);
    ponerSub(sub);
  }
  function ponerConsigna() {
    const hay = consignaAntes < 0 ? CONSIGNAS.length : CONSIGNAS.length - 1;
    let i = Math.floor(Math.random() * hay);
    if (consignaAntes >= 0 && i >= consignaAntes) i++;   // nunca la misma dos veces seguidas
    consignaAntes = i;
    consigna = { titulo: visor.titulo, fin: setTimeout(quitarConsigna, CONSIGNA.DURA_MS) };
    $("nowTitle").closest(".nowinfo").classList.add("consigna");
    ponerSub(SUB_VACIO);
    teclear($("nowTitle"), CONSIGNAS[i], CONSIGNA);
  }
  function quitarConsigna() {
    if (!consigna) return;
    clearTimeout(consigna.fin);
    consigna = null;
    $("nowTitle").closest(".nowinfo").classList.remove("consigna");
    ponerVisor(visor.titulo, visor.sub);
  }
  // Cada minuto entero que pasa sin tocar nada (con la biblioteca delante y la ventana a la vista) es una tirada.
  // `desde`: el último toque; si cambió, la cuenta empieza otra vez.
  function tirarConsigna(desde) {
    if (desde !== quietoDesde) {
      quietoDesde = desde;
      minutosTirados = 0;
    }
    const minutos = Math.floor((performance.now() - desde) / CONSIGNA.MINUTO_MS);
    if (minutos <= minutosTirados) return;
    minutosTirados = minutos;
    if (!consigna && vistaActual === "lib" && window.ventanaVisible() && Math.random() < CONSIGNA.PROBABILIDAD) ponerConsigna();
  }

  window.consolaAlSondear = (e, p) => {
    const antes = sonandoId, previo = estadoRepro, eraExterna = externa;
    estadoRepro = e.reproduccion;
    if (estadoRepro === "reproduciendo") activarGiro();
    const activo = e.reproduccion !== "detenido";
    externa = activo && !p;
    sonandoId = activo && p ? p.id : null;
    marcaAlbum.confirmar(sonandoId);
    if (sonandoId !== antes) {
      if (antes != null) {
        escuchadas.add(antes);
        // La fila que deja de sonar conserva un rastro de la franja que se apaga en un segundo.
        fantasma = antes;
        clearTimeout(fantasmaT);
        fantasmaT = setTimeout(() => { fantasma = null; pintarAhora(); }, DURACION_FANTASMA_MS);
      }
      segundos = new Map();
      if (sonandoId != null) {
        // La vista sigue al álbum que suena solo si estaba mostrando el de la pista anterior (o ninguno): si estás
        // mirando otro álbum, cambiar de pista no te lo quita de delante.
        const clave = claveDePista.get(sonandoId);
        const vistaEraLaQueSonaba = claveVista == null || antes == null || claveVista === claveDePista.get(antes);
        if (clave && vistaEraLaQueSonaba) claveVista = clave;
        if (antes != null) asentir();
        if (!enAlbum()) seguirColor(true);
      }
      if (!externa && portadaDe === "externa") portadaDe = null;
    }
    posBase = activo ? e.posicion || 0 : 0;
    posT = performance.now();
    durActual = e.duracion || (p && p.duracion) || 0;

    win.dataset.state = e.dac === "perdido" ? "error" : e.reproduccion === "reproduciendo" ? "rec" : e.reproduccion === "pausado" ? "hold" : "idle";
    const suena = e.reproduccion === "reproduciendo";
    const ico = suena ? ICO_PAUSA : ICO_PLAY;
    if ($("ico-play").innerHTML !== ico) $("ico-play").innerHTML = ico;
    const rotuloPlay = suena ? "Pausa" : e.reproduccion === "pausado" ? "Seguir" : "Reproducir";
    if ($("lbl-play").textContent !== rotuloPlay) $("lbl-play").textContent = rotuloPlay;
    $("lbl-play").classList.toggle("largo", !activo);
    $("btn-play").setAttribute("aria-pressed", String(activo));

    // Calidad en la ficha de la señal bajo las teclas: «CALIDAD ···· [PROCESADA]» y, debajo, el formato del archivo,
    // las flechas y lo que recibe el DAC («EQ › DAC 24/44.1»).
    const sig = $("sigBtn");
    let q, nombre, origen, destino, dac = "";
    if (e.dac === "perdido") {
      q = "err";
      nombre = "Sin DAC";
      origen = activo ? (p ? formato(p) : origenRuta(e.ruta_senal)) : "DAC";
      destino = "Sin DAC";
    } else if (activo && e.ruta_senal) {
      q = calidadActual(e) || "none";
      nombre = Q_NOMBRE[q] || "…";
      origen = p ? formato(p) : origenRuta(e.ruta_senal);
      [destino, dac] = destinoRuta(e, e.ruta_senal);
    } else {
      q = "none";
      nombre = activo ? "…" : "Parado";
      origen = "Estado";
      destino = "—";
    }
    sig.dataset.q = q;
    sig.classList.toggle("pausa", e.reproduccion === "pausado" && q !== "err");
    if ($("sigName").textContent !== nombre) $("sigName").textContent = nombre;
    if ($("lcdNombre").textContent !== nombre) $("lcdNombre").textContent = nombre;
    if ($("lcdOrigen").textContent !== origen) $("lcdOrigen").textContent = origen;
    if ($("lcdDestino").textContent !== destino) $("lcdDestino").textContent = destino;
    if ($("lcdDac").textContent !== dac) $("lcdDac").textContent = dac;
    const tituloSig = activo && q !== "none" ? `${nombre}: ${origen} → ${[destino, dac].filter(Boolean).join(" ")}. Clic: ruta de señal hasta el DAC` : "Calidad de la señal. Clic: ruta de señal hasta el DAC";
    if (sig.title !== tituloSig) sig.title = tituloSig;
    // Cambió la calidad o el archivo que suena (no la pausa): otra comprobación de BIOS.
    const claveFicha = q + "|" + origen;
    if (claveFichaAntes !== undefined && claveFicha !== claveFichaAntes) comprobarFicha();
    claveFichaAntes = claveFicha;

    // Lo que suena, en el visor: número y título arriba; artista, álbum y lugar en el álbum debajo.
    let titulo = "", sub = SUB_VACIO, artistaLib = "";
    if (activo && p) {
      const a = porClave.get(claveDePista.get(p.id));
      const n = a ? a.pistas.indexOf(p) + 1 || a.pistas.findIndex((x) => x.id === p.id) + 1 : 0;
      titulo = (p.numero != null ? String(p.numero).padStart(2, "0") + " · " : "") + (p.titulo || "");
      sub = {
        artista: p.artista || p.artista_album || "",
        album: [p.album, a && n ? `Pista ${n} de ${a.pistas.length}` : "", a?.variosDiscos && p.disco != null ? `Disco ${p.disco}` : ""].filter(Boolean).join(" · "),
      };
      artistaLib = a ? a.artista || "" : "";
    }
    visor.titulo = titulo;
    visor.sub = sub;
    if (visor.artistaLib !== artistaLib) {
      visor.artistaLib = artistaLib;
      $("nowArtista").disabled = !artistaLib;
      $("nowArtista").title = artistaLib ? `Ver todos los discos de ${artistaLib}` : "";
    }
    $("nowAlbum").disabled = !sub.album;
    if (consigna && consigna.titulo !== titulo) quitarConsigna();   // otra pista: vuelve lo que suena
    if (!consigna) ponerVisor(titulo, sub);

    pintarMarcaEq();

    pintarNombreSalida();
    if (externa || eraExterna || antes !== sonandoId || previo !== estadoRepro) pintarAhora();
    // De lo que llega aquí, a la rejilla de álbumes solo le afecta cuál suena (su marca): se repinta cuando cambia,
    // no cada 250 ms (lo demás lo repinta quien lo cambia: buscar, filtrar, cargar la biblioteca…).
    agrupar();
    const suenaAhora = estadoRepro !== "detenido" ? claveDePista.get(sonandoId) ?? null : null;
    if (suenaAhora !== suenaEnRejilla) {
      suenaEnRejilla = suenaAhora;
      if (vistaActual === "lib" && modoLib === "albumes") marcarAlbumes();
      contenedor.dispatchEvent(new Event("suena"));
    }
  };
  let suenaEnRejilla;

  // ================================================================ ventanitas: ruta de señal y salida

  function cerrarPops() {
    $("sigPop").hidden = true;
    $("outPop").hidden = true;
    $("sigBtn").setAttribute("aria-expanded", "false");
    $("btn-salida").setAttribute("aria-expanded", "false");
  }
  window.cerrarPops = cerrarPops;
  // Los menús que salen de la barra crecen hacia arriba: nunca pasan de la barra superior (ni de la de título). Si no
  // caben, se desplazan por dentro.
  function ajustarPop(el) {
    if (!el || el.hidden) return;
    const abajo = (id) => { const x = $(id); if (!x) return 0; const r = x.getBoundingClientRect(); return r.height ? r.bottom : 0; };
    const techo = Math.max(abajo("titulo-barra"), abajo("sup")) + POP_MARGEN_TECHO_PX;
    el.style.maxHeight = `${Math.max(POP_ALTO_MIN_PX, Math.floor(el.getBoundingClientRect().bottom - techo))}px`;
  }
  const ajustarPops = () => ["sigPop", "outPop"].forEach((id) => ajustarPop($(id)));
  window.addEventListener("resize", ajustarPops);
  // la barra inferior cambia de alto (reducida al recorrer la biblioteca, o vuelve): los menús abiertos se reajustan
  // en cada paso de la animación
  new ResizeObserver(ajustarPops).observe(document.querySelector(".transport"));
  const popAbierto = () => !$("sigPop").hidden || !$("outPop").hidden;
  $("sigBtn").addEventListener("click", (e) => {
    e.stopPropagation();
    const abrir = $("sigPop").hidden;
    cerrarPops();
    $("sigPop").hidden = !abrir;
    if (abrir) dibujarSenal(estado && estado.reproduccion !== "detenido" ? estado.ruta_senal : null);
    $("sigBtn").setAttribute("aria-expanded", String(abrir));
    ajustarPop($("sigPop"));
  });
  // La fila «Opciones» del menú fijo abre las Opciones (F10). El «Acerca de» vive en Opciones › Acerca de; la banda
  // «Acracia» abre la ventana secreta (acrstat.js).
  $("btn-opciones-barra").addEventListener("click", () => $("btn-opciones").click());
  try {
    const app = window.__TAURI__ && window.__TAURI__.app;
    if (app && app.getVersion) app.getVersion().then((v) => { $("ac-version").textContent = v; }).catch(() => {});
  } catch {}
  $("btn-salida").addEventListener("click", (e) => {
    e.stopPropagation();
    const abrir = $("outPop").hidden;
    cerrarPops();
    if (!abrir) return;
    pintarSalidas();
    if (typeof pintarAtenuador === "function") pintarAtenuador();
    $("outPop").hidden = false;
    $("btn-salida").setAttribute("aria-expanded", "true");
    ajustarPop($("outPop"));
    // Se abre con la lista que había; se vuelve a leer detrás y, si cambió, se repinta sin cerrar el menú.
    refrescarSalidas();
  });
  let refrescoSalidas = null;
  function refrescarSalidas() {
    if (refrescoSalidas || !window.refrescarDispositivos) return;
    refrescoSalidas = window.refrescarDispositivos()
      .then((cambio) => {
        if (!cambio) return;
        pintarNombreSalida();
        if ($("outPop").hidden) return;
        pintarSalidas();
        ajustarPop($("outPop"));
      })
      .catch((e) => console.error("Salidas", e))
      .finally(() => { refrescoSalidas = null; });
  }
  document.addEventListener("click", (e) => {
    if (popAbierto() && !e.target.closest("#sigPop, #outPop, dialog")) cerrarPops();
  });

  // Cada salida en una fila: el nombre (cortado con «…» si no cabe; entero en el título) y, a la derecha, el tipo
  // corto. El paréntesis final que añade el motor («WASAPI exclusivo», «ASIO»…) pasa a ser ese tipo.
  const SUFIJO_SALIDA = /\s*\((WASAPI exclusivo|ASIO|ASIO, pasa por el mezclador de Windows|Windows, compartida|PipeWire, compartida|sin sonido, pruebas)\)\s*$/;
  // Las salidas van agrupadas por API, cada grupo con su separador: WASAPI (las exclusivas y la del
  // sistema, compartida), ASIO… en el orden en que aparece cada API. Dentro del grupo, el tipo solo dice si es
  // exclusiva o compartida (el ASIO normal no lleva nada: ya lo dice el separador).
  const GRUPO_SALIDA = Object.freeze({ WASAPI: "WASAPI", ASIO: "ASIO", ALSA: "ALSA", Prueba: "Pruebas" });
  function partesSalida(o) {
    const t = o.textContent, api = o.dataset.api || "", excl = o.dataset.excl === "1";
    const nombre = t.replace(SUFIJO_SALIDA, "").replace(/\(\d+\s*-\s*/, "(") || t;
    const tipo = !api || api === "Prueba" ? "" : !excl ? "Compartida" : api === "ASIO" ? "" : "Exclusiva";
    return { nombre, tipo, grupo: GRUPO_SALIDA[api] || api };
  }
  function pintarSalidas() {
    const sel = $("dispositivo");
    const filas = [...sel.options].map((o, i) => ({ i, ...partesSalida(o) }));
    const orden = [...new Set(filas.map((f) => f.grupo))];
    filas.sort((a, b) => orden.indexOf(a.grupo) - orden.indexOf(b.grupo) || a.i - b.i);
    let grupo = null;
    const html = filas
      .map(({ i, nombre, tipo, grupo: g }) => {
        const separador = g && g !== grupo ? `<li class="grupo" role="separator">${esc(g)}</li>` : "";
        grupo = g;
        const o = sel.options[i];
        return separador + `<li><button role="menuitemradio" aria-checked="${i === sel.selectedIndex}" data-i="${i}" title="${esc(o.textContent)}"><span class="mk"></span><span class="od">${esc(nombre)}</span><span class="tipo">${esc(tipo)}</span></button></li>`;
      })
      .join("") || `<li class="spsub">No hay salidas</li>`;
    if ($("outList").innerHTML !== html) $("outList").innerHTML = html;
  }
  $("outList").addEventListener("click", (e) => {
    const b = e.target.closest("button[data-i]");
    if (!b) return;
    const sel = $("dispositivo");
    const i = Number(b.dataset.i);
    if (i === sel.selectedIndex) return;
    sel.selectedIndex = i;
    sel.dispatchEvent(new Event("change"));
    pintarSalidas();
    pintarNombreSalida();
    avisar(`Salida: ${sel.options[i].textContent}`);
  });
  // Nombre corto de la salida en el menú: «TempoTec Sonata BHD» → «Sonata». Las palabras genéricas de Windows
  // (Device, Speakers…) no cuentan: se busca la marca también entre paréntesis y, si no queda nada, va en español.
  const RELLENO = new Set(["de", "del", "la", "el", "the", "of", "y", "and", "usb", "dac", "audio", "device", "devices", "dispositivo", "speakers", "speaker",
    "headphones", "headphone", "altavoces", "auriculares", "output", "salida", "driver", "asio", "wasapi", "exclusivo", "compartido", "high", "definition", "digital", "interface"]);
  function nombreCorto(t) {
    const s = String(t || "").replace(/\((R|TM)\)/gi, ""), dentro = (s.match(/\(([^)]*)\)/) || [])[1] || "";
    const limpiar = (x) => x.split(/[\s:]+/).filter((w) => w && !RELLENO.has(w.toLowerCase()) && !/^[A-Z0-9]{1,4}$/.test(w) && /[a-zà-ÿ]{2}/i.test(w));
    for (const parte of [s.replace(/\(.*$/, ""), dentro]) {
      const p = limpiar(parte);
      if (p.length) return p.length >= 2 ? p[1] : p[0];
    }
    const l = s.toLowerCase();
    return /headphone|auricular/.test(l) ? "Auriculares" : /speaker|altavoc/.test(l) ? "Altavoces" : /usb/.test(l) ? "DAC USB" : s ? "Dispositivo" : "Salida";
  }
  function pintarNombreSalida() {
    const sel = $("dispositivo");
    const o = sel.options[sel.selectedIndex];
    const t = document.body.classList.contains("modo-sistema") ? "Windows" : nombreCorto(o && o.textContent);
    if ($("lbl-salida").textContent !== t) $("lbl-salida").textContent = t;
    $("btn-salida").title = `Salida: ${o ? o.textContent : "ninguna"}. A qué dispositivo va el audio y su volumen (F2)`;
  }

  // ================================================================ disco y kaiju

  // El disco se lee y reescribe píxel a píxel al pintarlo (papel deslavado): su contexto se crea
  // aquí con willReadFrequently, porque la primera llamada fija cómo es.
  $("disc").getContext("2d", { willReadFrequently: true });
  const go = $("over").getContext("2d");
  // Tono (0–360) de un color CSS. Se recuerda el último, que es casi siempre el mismo.
  const lienzoTono = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  let tonoVistoDe = null, tonoCalculado = TONO_POR_DEFECTO;
  // Tono (grados) de un color RGB que no es gris (mx > mn).
  function tonoRgb(r, g, b, mx, mn) {
    const h = mx === r ? ((g - b) / (mx - mn)) % SECTORES_TONO : mx === g ? (b - r) / (mx - mn) + SECTOR_VERDE : (r - g) / (mx - mn) + SECTOR_AZUL;
    return (h * (GRADOS_VUELTA / SECTORES_TONO) + GRADOS_VUELTA) % GRADOS_VUELTA;
  }
  function tonoDe(color) {
    const valor = color || COLOR_POR_DEFECTO;
    if (valor === tonoVistoDe) return tonoCalculado;
    tonoVistoDe = valor;
    lienzoTono.clearRect(0, 0, 1, 1);
    lienzoTono.fillStyle = valor;
    lienzoTono.fillRect(0, 0, 1, 1);
    const [r, g, b] = lienzoTono.getImageData(0, 0, 1, 1).data, mx = Math.max(r, g, b), mn = Math.min(r, g, b);
    if (mx === mn) return (tonoCalculado = TONO_POR_DEFECTO);
    return (tonoCalculado = tonoRgb(r, g, b, mx, mn));
  }
  // Disco: etiqueta de vinilo impresa (el usuario pasó la de «Commander Tom – Are Am Eye?»): aro oscuro con el
  // texto corriendo alrededor, centro con una mancha de impresión en trama de puntos del tono de la portada,
  // letra con serifa y un filtro de papel deslavado (tinta gastada, zonas desteñidas, grano). Se pinta a 896 px,
  // sin pixelar, y gira (CSS) mientras suena. Las texturas de ruido se calculan una sola vez.
  function hslRgb(h, s, l) {
    s /= POR_CIENTO;
    l /= POR_CIENTO;
    const k = (n) => (n + h / (GRADOS_VUELTA / HSL_TRAMOS)) % HSL_TRAMOS, a = s * Math.min(l, 1 - l);
    const f = (n) => l - a * Math.max(-1, Math.min(k(n) - HSL_SUBIDA, Math.min(HSL_BAJADA - k(n), 1)));
    return [f(HSL_DESFASE.r) * CANAL_MAX, f(HSL_DESFASE.g) * CANAL_MAX, f(HSL_DESFASE.b) * CANAL_MAX];
  }
  function ruido(seed) {
    const H = (x, y) => (hash(x, y, seed) & MASCARA_16_BITS) / MASCARA_16_BITS, S = (t) => t * t * (3 - 2 * t);   // smoothstep
    return (x, y) => {
      const xi = Math.floor(x), yi = Math.floor(y), xf = S(x - xi), yf = S(y - yi);
      const a = H(xi, yi), b = H(xi + 1, yi), c = H(xi, yi + 1), d = H(xi + 1, yi + 1);
      return a + (b - a) * xf + (c - a) * yf + (a - b - c + d) * xf * yf;
    };
  }
  let vinilo = null;
  function prepararVinilo(P) {
    const V = VINILO;
    const n1 = ruido(V.SEMILLA_MANCHA), n2 = ruido(V.SEMILLA_PAPEL), n3 = ruido(V.SEMILLA_GRANO), M = new Float32Array(P * P), W = new Float32Array(P * P), G = new Float32Array(P * P);
    const fbm = (n, x, y, oct) => {
      let s = 0, a = 0.5, f = 1, t = 0;
      for (let o = 0; o < oct; o++) {
        s += a * n(x * f, y * f);
        t += a;
        a *= 0.5;
        f *= V.FBM_FRECUENCIA;
      }
      return s / t;
    };
    for (let y = 0; y < P; y++) {
      for (let x = 0; x < P; x++) {
        const i = y * P + x, u = x / P, v = y / P;
        M[i] = fbm(n1, u * V.MANCHA_ESCALA, v * V.MANCHA_ESCALA, V.MANCHA_OCTAVAS);
        W[i] = fbm(n2, u * V.PAPEL_ESCALA, v * V.PAPEL_ESCALA, V.PAPEL_OCTAVAS);
        G[i] = n3(x * V.GRANO_ESCALA, y * V.GRANO_ESCALA) - 0.5 + (Math.random() - 0.5) * V.GRANO_AZAR;
      }
    }
    // motas donde la tinta de las letras no agarró
    const motas = document.createElement("canvas");
    motas.width = motas.height = P;
    const gm = motas.getContext("2d");
    for (let k = 0; k < (P * P) / V.PX_POR_MOTA; k++) {
      gm.fillStyle = `rgba(0,0,0,${V.MOTA_ALFA_MIN + Math.random() * V.MOTA_ALFA_RANGO})`;
      gm.beginPath();
      gm.arc(Math.random() * P, Math.random() * P, V.MOTA_RADIO_MIN + Math.random() * V.MOTA_RADIO_RANGO, 0, VUELTA);
      gm.fill();
    }
    const capa = document.createElement("canvas");
    capa.width = capa.height = P;
    vinilo = { P, M, W, G, motas, capa, geo: geometriaEtiqueta(P, M, W) };
    hiloDisco.vinilo(vinilo);
  }
  // Lo que en el fondo de la etiqueta (paso 1 de pintarDiscoAhora) no depende del disco que suena: qué puntos caen
  // dentro, su borde, su distancia al centro de su celda de la trama, la variación del papel, la transparencia del
  // canto, si son del aro y qué punto de la portada (de LUMINANCIA_LADO_PX de lado) les toca. Se calcula una vez por
  // tamaño; luego cada disco nuevo solo mezcla colores. Mismas cuentas y en el mismo orden: el disco sale idéntico.
  function geometriaEtiqueta(P, M, W) {
    const E = ETIQUETA, dx = DC[0] * P, dy = DC[1] * P, R = DR * P, Rin = R * E.RADIO_INTERIOR;
    const celda = (E.CELDA_TRAMA_PX * P) / DISCO_DISENO_PX, cs = Math.SQRT1_2, pn = LUMINANCIA_LADO_PX;
    let n = 0;
    for (let y = 0; y < P; y++) for (let x = 0; x < P; x++) if (Math.hypot(x - dx, y - dy) <= R + 1) n++;
    const g = {
      n, celda,
      punto: new Int32Array(n), borde: new Float64Array(n), dist: new Float64Array(n), vari: new Float64Array(n),
      alfa: new Uint8ClampedArray(n), enAro: new Uint8Array(n), luz: new Int32Array(n),
    };
    let j = 0;
    for (let y = 0; y < P; y++) {
      for (let x = 0; x < P; x++) {
        const i = y * P + x, rr = Math.hypot(x - dx, y - dy);
        if (rr > R + 1) continue;
        g.punto[j] = i;
        g.borde[j] = Math.min(1, Math.max(0, (rr - Rin * E.BORDE_DESDE) / (Rin * E.BORDE_ANCHO) + (M[i] - 0.5) * E.BORDE_RUIDO));
        const u = (x * cs + y * cs) / celda, v = (-x * cs + y * cs) / celda, fu = u - Math.floor(u) - 0.5, fv = v - Math.floor(v) - 0.5;
        g.dist[j] = Math.hypot(fu, fv) * celda;
        g.vari[j] = 1 + (M[i] - 0.5) * E.VARIACION_MANCHA + (W[i] - 0.5) * E.VARIACION_PAPEL;
        g.alfa[j] = CANAL_MAX * Math.min(1, Math.max(0, R + 0.5 - rr));
        g.enAro[j] = rr > Rin ? 1 : 0;
        const cu = Math.min(pn - 1, Math.max(0, (((x - dx) / (2 * Rin) + 0.5) * pn) | 0)), cv = Math.min(pn - 1, Math.max(0, (((y - dy) / (2 * Rin) + 0.5) * pn) | 0));
        g.luz[j] = cv * pn + cu;
        j++;
      }
    }
    return g;
  }
  const hiloDisco = crearPintorDisco(ETIQUETA);
  window.__discoEnHilo = hiloDisco.activo;   // para las pruebas
  // El fondo ya pintado: si solo cambia la pista (mismo álbum, mismo color), no se vuelve a pintar.
  let fondoDisco = null;
  // Texto letra a letra sobre un arco (sentido horario), repartido para llenarlo; si no cabe, encoge la letra.
  function textoEnArco(g, txt, cx, cy, r, desde, hasta, tam) {
    let letras = [...txt], anchos, total;
    for (;;) {
      g.font = `${Math.round(tam)}px ${SERIF}`;
      anchos = letras.map((ch) => g.measureText(ch).width);
      total = anchos.reduce((a, b) => a + b, 0);
      if (total <= (hasta - desde) * r * ARCO_LLENO || tam < ARCO_LETRA_MIN_PX) break;
      tam *= ARCO_ENCOGE;
    }
    const extra = Math.max(0, ((hasta - desde) * r - total) / Math.max(1, letras.length - 1));
    let a = desde;
    g.textAlign = "center";
    g.textBaseline = "middle";
    letras.forEach((ch, k) => {
      const m = a + anchos[k] / 2 / r;
      if (m > hasta) return;
      g.save();
      g.translate(cx + Math.cos(m) * r, cy + Math.sin(m) * r);
      g.rotate(m + Math.PI / 2);
      g.fillText(ch, 0, 0);
      g.restore();
      a += (anchos[k] + extra) / r;
    });
  }
  // Escribe centrado y, si no cabe en `ancho`, encoge la letra (y como último recurso corta con «…»).
  function centrado(g, t, x, y, tam, ancho, estilo = "") {
    let s = String(t || "");
    for (let k = 0; k < CENTRADO_INTENTOS; k++) {
      g.font = `${estilo} ${Math.round(tam)}px ${SERIF}`;
      if (g.measureText(s).width <= ancho) break;
      tam *= CENTRADO_ENCOGE;
    }
    while (s.length > 2 && g.measureText(s).width > ancho) s = s.slice(0, -2) + "…";
    g.fillText(s, x, y);
  }
  // Pintar el disco cuesta (la etiqueta punto a punto, a 896 px: unos 50 ms con otro álbum, la mayor parte en su hilo):
  // los avisos seguidos se juntan en uno por cuadro de pantalla.
  let discoPedido = 0;
  function pintarDisco() {
    if (!discoPedido) discoPedido = requestAnimationFrame(() => { discoPedido = 0; pintarDiscoConRespaldo(); });
  }
  function pintarDiscoConRespaldo() {
    const usabaHilo = hiloDisco.activo();
    return pintarDiscoAhora().catch((e) => {
      console.error("Disco", e);
      // Reintentar solo al perder el hilo, nunca en bucle si falla el lienzo.
      if (usabaHilo && !hiloDisco.activo()) pintarDisco();
    });
  }
  // El disco se compone aparte y el lienzo que se ve cambia de una vez, ya terminado: nunca se ve a medias. Cada pintado
  // nuevo deja sin efecto los que aún no acabaron (devuelven false).
  const saturacionDisco = () => (enGris() ? ETIQUETA.SATURACION_GRIS : fuerte ? ETIQUETA.SATURACION_FUERTE : 1);
  const colorPapel = (h, sk) => hslRgb(h, Math.min(POR_CIENTO, ETIQUETA.PAPEL.s * sk), fuerte ? ETIQUETA.PAPEL.lFuerte : ETIQUETA.PAPEL.l);
  // El papel ya deslavado, como se ve en el disco (la media de disco-puntos.js, deslavar).
  function tonoDelDisco() {
    const E = ETIQUETA, papel = colorPapel(tonoVisto != null ? tonoVisto : tonoDe(PAL.a), saturacionDisco());
    const gris = papel.reduce((a, b) => a + b, 0) / papel.length;
    const [r, g, b] = papel.map((v, c) => {
      const agrisado = v + (gris - v) * E.DESLAVADO.gris;
      return Math.round(agrisado + (E.DESTENIDO[c] - agrisado) * E.DESTENIDO_MEDIO);
    });
    return `rgb(${r} ${g} ${b})`;
  }
  const lienzoComposicion = document.createElement("canvas");
  const gComposicion = lienzoComposicion.getContext("2d", { willReadFrequently: true });
  let pintadoDisco = 0;
  async function pintarDiscoAhora() {
    const yo = ++pintadoDisco;
    const c = $("disc"), P = c.width, dx = DC[0] * P, dy = DC[1] * P, R = DR * P;
    if (!vinilo || vinilo.P !== P) prepararVinilo(P);
    if (lienzoComposicion.width !== P) lienzoComposicion.width = lienzoComposicion.height = P;
    const g = gComposicion, v = vinilo, { motas, capa } = v;
    const E = ETIQUETA;
    const h = tonoVisto != null ? tonoVisto : tonoDe(PAL.a), sk = saturacionDisco();
    const papel = colorPapel(h, sk), tinta = hslRgb(h, E.TINTA.s * sk, E.TINTA.l), aro = hslRgb(h, E.ARO.s * sk, E.ARO.l), destenido = E.DESTENIDO;
    const crema = E.CREMA, Rin = R * E.RADIO_INTERIOR;
    // 1) fondo: el tono de la portada con la mancha en trama de puntos (45°); el aro oscuro, con el borde también en trama
    // (en su hilo, mientras aquí se escribe lo impreso)
    const f = fondoDisco, lum = lumPortada;
    const fondoListo = f && f.vinilo === v && f.h === h && f.sk === sk && f.fuerte === fuerte && f.lum === lum ? f
      : hiloDisco.fondo(v, g.createImageData(P, P), lum && lum.L, papel, tinta, aro).then((img) => ({ vinilo: v, h, sk, fuerte, lum, img }));
    // 2) lo impreso, en una capa aparte para gastarle la tinta
    const t = capa.getContext("2d");
    t.clearRect(0, 0, P, P);
    t.fillStyle = crema;
    t.strokeStyle = crema;
    const a = externa ? null : albumVisto(), m = a && a.muestra;
    const artista = externa ? $("artista").textContent : a ? a.artista : "";
    const titulo = externa ? $("titulo").textContent : a ? a.album : "";
    const fmt = m ? `${nombreFormato(m)}${m.frecuencia ? ` ${+(m.frecuencia / HZ_POR_KHZ).toFixed(1)} kHz` : ""}${m.bits ? ` ${m.bits} bit` : ""}` : "file";
    const codigo = a ? (a.album.replace(/[^A-Za-z0-9]/g, "").slice(0, E.LETRAS_CODIGO).toUpperCase() || E.CODIGO_SIN_ALBUM) + "-" + ((hashTexto(a.clave) % E.CODIGO_RANGO) + E.CODIGO_BASE) : E.CODIGO_SIN_ALBUM;
    if (a || externa) {
      const min = a ? Math.max(1, Math.round(a.duracion / SEGUNDOS_POR_MINUTO)) : 0;
      textoEnArco(t, `written by ${artista}, produced by ${artista}, mastered from ${fmt}. ${codigo}.${a ? ` Program ${min} minutes approx.` : ""} NO GODS, NO MASTERS, NO PATENTS, NO LANDLORDS, ONLY COMMONS.`,
        dx, dy, R * E.TEXTO_ARCO_RADIO, -Math.PI / 2 + E.TEXTO_ARCO_MARGEN_RAD, Math.PI * 1.5 - E.TEXTO_ARCO_MARGEN_RAD, R * E.TEXTO_ARCO_LETRA);
      t.textAlign = "center";
      t.textBaseline = "alphabetic";
      centrado(t, titulo, dx, dy - R * E.TITULO.y, R * E.TITULO.letra, R * E.TITULO.ancho);
      centrado(t, artista, dx, dy - R * E.ARTISTA.y, R * E.ARTISTA.letra, R * E.ARTISTA.ancho);
      if (a) centrado(t, `- ${a.pistas.length} ${a.pistas.length === 1 ? "TRACK" : "TRACKS"} · ${Math.floor(a.duracion / SEGUNDOS_POR_MINUTO)}:${pad(Math.round(a.duracion % SEGUNDOS_POR_MINUTO))} -`, dx, dy - R * E.PISTAS.y, R * E.PISTAS.letra, R * E.PISTAS.ancho, "italic");
    }
    // (la raya negra que separaba el centro ya no se pinta: ahí va el anillo prensado en relieve, en pintarEncima)
    // izquierda: recuadro con el formato y sello circular; derecha: la A en un círculo y el nombre del programa
    const F = E.FORMATO, fx = dx - R * F.x, fy = dy - R * F.y;
    t.lineWidth = (E.FORMATO_TRAZO_PX * P) / DISCO_DISENO_PX;
    t.textAlign = "center";
    t.textBaseline = "alphabetic";
    t.strokeRect(fx - R * F.cajaX, fy - R * F.cajaY, R * F.cajaAncho, R * F.cajaAlto);
    centrado(t, m ? nombreFormato(m) : E.FORMATO_DESCONOCIDO, fx, fy, R * F.letra, R * F.ancho, "bold");
    t.beginPath();
    t.arc(fx, fy + R * E.SELLO.y, R * E.SELLO.radio, 0, VUELTA);
    t.stroke();
    t.font = `bold ${Math.round(R * E.SELLO.letra)}px ${SERIF}`;
    t.fillText("LC", fx, fy + R * E.SELLO.texto);
    // el nombre del programa, con la primera A como la A del anarquismo (en su círculo, la A sale por arriba y el
    // travesaño por los lados)
    {
      const fs = Math.round(R * E.NOMBRE.letra), cx0 = dx + R * E.NOMBRE.x, yb = dy - R * E.NOMBRE.y + fs * E.NOMBRE.base;
      t.font = `${fs}px ${SERIF}`;
      const resto = "CRACIA", wr = t.measureText(resto).width, r = fs * E.A_RADIO, hueco = fs * E.A_HUECO;
      const x0 = cx0 - (2 * r + hueco + wr) / 2, cx = x0 + r, cy = yb - fs * E.A_ALTURA;
      t.save();
      t.translate(cx, cy);
      t.scale(r, r);
      t.lineWidth = E.A_CIRCULO;
      t.beginPath();
      t.arc(0, 0, 1, 0, VUELTA);
      t.stroke();
      t.fill(A_ANARQUIA);
      t.restore();
      t.textAlign = "left";
      t.fillText(resto, x0 + 2 * r + hueco, yb);
      t.textAlign = "center";
    }
    // abajo: las pistas en cursiva (la que suena entera, las demás algo apagadas); con muchas, la letra baja
    if (a) {
      const iS = iSonando(a), n = a.pistas.length, cab = Math.min(n, E.MAX_PISTAS), paso = Math.min(R * E.LISTA_PASO, (R * E.LISTA_ALTO) / cab);
      a.pistas.slice(0, cab).forEach((p, i) => {
        const y = dy + R * E.LISTA_Y + i * paso, ancho = 2 * Math.sqrt(Math.max(0, Rin * Rin - (y - dy + paso) ** 2)) * E.LISTA_ANCHO;
        t.globalAlpha = i === iS ? 1 : E.ALFA_OTRAS_PISTAS;
        const txt = i === cab - 1 && n > cab ? `… ${n - cab + 1} más` : `${p.numero ?? i + 1}. ${p.titulo}`;
        centrado(t, txt, dx, y, Math.min(R * E.LISTA_LETRA, paso * E.LISTA_LETRA_PASO), ancho, "italic");
      });
      t.globalAlpha = 1;
    }
    // tinta gastada: motas que se comen parte de lo impreso
    t.globalCompositeOperation = "destination-out";
    t.drawImage(motas, 0, 0);
    t.globalCompositeOperation = "source-over";
    const fondo = await fondoListo;
    if (yo !== pintadoDisco) return false;
    fondoDisco = fondo;
    g.putImageData(fondo.img, 0, 0);
    g.save();
    g.beginPath();
    g.arc(dx, dy, R, 0, VUELTA);
    g.clip();
    g.globalAlpha = E.ALFA_IMPRESO;
    g.drawImage(capa, 0, 0);
    g.restore();
    // 3) papel deslavado: cuanto más clara la zona, más se destiñe (la tinta oscura aguanta); algo de grano
    const lavada = await hiloDisco.deslavar(v, g.getImageData(0, 0, P, P), destenido);
    if (yo !== pintadoDisco) return false;
    g.putImageData(lavada, 0, 0);
    // rozaduras circulares, muy tenues
    g.save();
    g.beginPath();
    g.arc(dx, dy, R, 0, VUELTA);
    g.clip();
    g.lineWidth = 1;
    const Z = E.ROZADURA, sem = E.SEMILLA_ROZADURAS;
    for (let k = 0; k < E.ROZADURAS; k++) {
      const r = R * (Z.radio + (hash(k, 3, sem) % Z.radioAzar) / MILESIMAS), a0 = (hash(k, 4, sem) % Z.anguloAzar) / CENTESIMAS;
      g.strokeStyle = `rgba(${Z.color},${Z.alfa + (hash(k, 5, sem) % Z.alfaAzar) / MILESIMAS})`;
      g.beginPath();
      g.arc(dx, dy, r, a0, a0 + Z.largo + (hash(k, 6, sem) % Z.largoAzar) / CENTESIMAS);
      g.stroke();
    }
    g.restore();
    // 4) el agujero del eje: transparente, deja ver lo que hay detrás (antes era un círculo blanco)
    g.globalCompositeOperation = "destination-out";
    g.beginPath();
    g.arc(dx, dy, R * E.AGUJERO, 0, VUELTA);
    g.fill();
    g.globalCompositeOperation = "source-over";
    // 5) al lienzo que se ve, de una vez
    const gv = c.getContext("2d");
    gv.save();
    gv.globalCompositeOperation = "copy";
    gv.drawImage(lienzoComposicion, 0, 0);
    gv.restore();
    if (!preparando) mostrarDisco();
    return true;
  }
  // Encima del disco (capa que NO gira): el relieve del centro, el anillo prensado alrededor del agujero como en los
  // vinilos de verdad. Va aquí y no en el disco para que la luz se quede quieta (arriba a la izquierda) mientras la
  // etiqueta gira debajo: un lomo fino con filo claro hacia la luz y sombra al otro lado, la meseta de dentro apenas
  // más clara y el borde del agujero hundido. (El anillo de volumen y el arco de avance se quitaron hace tiempo.)
  function pintarEncima() {
    const P = go.canvas.width, dx = DC[0] * P, dy = DC[1] * P, R = DR * P, u = P / ESCENA_PX.alto;
    go.clearRect(0, 0, P, P);
    const rA = R * RELIEVE.ANILLO, rH = R * RELIEVE.AGUJERO, LUZ = RELIEVE.LUZ_RAD;
    // Un aro que brilla según mira a la luz: se pinta por tramos, cada uno con la fuerza de cos(ángulo − luz),
    // así el brillo se apaga poco a poco alrededor en vez de ser una raya igual por todas partes.
    const aro = (r, ancho, rgb, fuerza, haciaLuz, borroso, dxy = 0) => {
      go.filter = borroso ? `blur(${borroso}px)` : "none";
      go.lineWidth = ancho;
      const N = RELIEVE.TRAMOS;
      for (let k = 0; k < N; k++) {
        const a0 = (k / N) * VUELTA, a1 = ((k + RELIEVE.TRAMO_LARGO) / N) * VUELTA;
        const c = Math.cos((a0 + a1) / 2 - LUZ) * (haciaLuz ? 1 : -1);
        if (c <= 0) continue;
        go.strokeStyle = `rgba(${rgb},${(fuerza * c ** RELIEVE.CURVA_BRILLO).toFixed(3)})`;
        go.beginPath();
        go.arc(dx + dxy, dy + dxy, r, a0, a1);
        go.stroke();
      }
    };
    go.save();
    // el lomo del anillo prensado: brillo fino y algo difuso hacia la luz, sombra suave en el lado contrario
    // y el borde del agujero, apenas hundido: sombra del lado de la luz, brillo enfrente
    for (const a of RELIEVE.AROS) {
      aro((a.en === "anillo" ? rA : rH) + a.fuera * u, a.ancho * u, a.brillo ? RELIEVE.BRILLO : RELIEVE.SOMBRA, a.fuerza, a.haciaLuz, a.difumina * u);
    }
    go.restore();
  }

  function fitArt() {
    if (reposo === 2) return colocarReposo();   // en el reposo la figura va a la esquina
    const h = $("artbox").clientHeight;
    if (h) $("artscale").style.transform = `scale(${h / ESCENA_PX.alto})`;
  }
  new ResizeObserver(fitArt).observe($("artbox"));
  // ---- la figura junto al disco: el dragón (ASCII, carácter a carácter) o una de braille (punto a punto)
  function ponerDragon(k, caja) {
    caja.style.left = AX + "px";
    caja.style.top = AY + "px";
    caja.style.setProperty("--ks", KS);
    k.innerHTML = ART.map((l, r) => [...l].map((ch) => (ch === " " ? "<span> </span>" :
      `<span data-r="${r}" class="${ch === "@" ? "e" : "`',\";".includes(ch) ? "m" : ""}">${esc(ch)}</span>`)).join("")).join("\n");
    // La fila va por CSSOM (la CSP bloquea style="" en el HTML).
    for (const s of k.querySelectorAll("span[data-r]")) s.style.setProperty("--r", s.dataset.r);
    const pe = document.createElement("div");
    pe.className = "pecho";
    pe.textContent = PECHO;
    k.appendChild(pe);
    // centrado en su sitio (el ancho útil son 28 de sus 33 columnas: la última línea trae espacios de más)
    const colocar = () => {
      const ancho = (pe.offsetWidth * PECHO_COLUMNAS_UTILES) / PECHO_COLUMNAS, alto = pe.offsetHeight;
      pe.style.setProperty("--px", PECHO_COL * LETRA_KAIJU_PX.ancho - ancho / 2 + "px");
      pe.style.setProperty("--py", PECHO_FILA * LETRA_KAIJU_PX.alto - alto / 2 + "px");
    };
    colocar();
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(colocar);
  }

  // Braille → puntos: filas de booleanos, 2 × 4 por carácter.
  function puntosBraille(texto) {
    const lineas = texto.split("\n").map((l) => [...l]);
    const ancho = Math.max(...lineas.map((l) => l.length)) * BRAILLE.ANCHO;
    const p = Array.from({ length: lineas.length * BRAILLE.ALTO }, () => new Array(ancho).fill(false));
    lineas.forEach((l, fila) => l.forEach((ch, col) => {
      const v = ch.codePointAt(0) - BRAILLE.BASE;
      BRAILLE.BITS.forEach(([x, y], bit) => { if (v > 0 && (v >> bit) & 1) p[fila * BRAILLE.ALTO + y][col * BRAILLE.ANCHO + x] = true; });
    }));
    return p;
  }
  // solo la parte con puntos
  function recortarPuntos(p) {
    const filas = p.map((f, y) => (f.includes(true) ? y : -1)).filter((y) => y >= 0);
    const cols = p[0].map((_, x) => (p.some((f) => f[x]) ? x : -1)).filter((x) => x >= 0);
    return p.slice(filas[0], filas[filas.length - 1] + 1).map((f) => f.slice(cols[0], cols[cols.length - 1] + 1));
  }
  // Solo el contorno: se queda cada punto que tenga algún vecino (arriba, abajo, a los lados) apagado. Abierta por
  // abajo, bajo la última fila con puntos la figura sigue (cuenta como encendido): el borde de abajo no se dibuja.
  function contornoPuntos(p, abiertaAbajo) {
    const ultima = p.findLastIndex((f) => f.includes(true));
    const en = (y, x) => (abiertaAbajo && y > ultima ? !!p[ultima][x] : !!(p[y] && p[y][x]));
    return p.map((f, y) => f.map((v, x) => v && !(en(y - 1, x) && en(y + 1, x) && en(y, x - 1) && en(y, x + 1))));
  }
  // La A del pecho reducida a lado × lado puntos y puesta en la figura, en un círculo despejado (como en el dragón).
  function ponerSello(p, { x, y, lado }) {
    const a = recortarPuntos(puntosBraille(PECHO)), alto = a.length, ancho = a[0].length;
    const a2 = Array.from({ length: lado }, () => new Array(lado).fill(false));
    const tramo = (i, n) => [Math.floor((i * n) / lado), Math.max(Math.floor((i * n) / lado) + 1, Math.ceil(((i + 1) * n) / lado))];
    for (let j = 0; j < lado; j++) {
      const [y0, y1] = tramo(j, alto);
      for (let i = 0; i < lado; i++) {
        const [x0, x1] = tramo(i, ancho);
        let llenos = 0;
        for (let yy = y0; yy < y1; yy++) for (let xx = x0; xx < x1; xx++) llenos += a[yy][xx];
        a2[j][i] = llenos / ((y1 - y0) * (x1 - x0)) > BRAILLE.SELLO_UMBRAL;
      }
    }
    const c = (lado - 1) / 2, radio = lado / 2 + BRAILLE.SELLO_AIRE;
    for (let j = -BRAILLE.SELLO_AIRE; j < lado + BRAILLE.SELLO_AIRE; j++) {
      for (let i = -BRAILLE.SELLO_AIRE; i < lado + BRAILLE.SELLO_AIRE; i++) {
        if (!p[y + j] || p[y + j][x + i] === undefined || Math.hypot(i - c, j - c) > radio) continue;
        p[y + j][x + i] = !!(a2[j] && a2[j][i]);
      }
    }
  }
  // Un trazo por renglón de braille (para que aparezcan de arriba abajo, como el dragón); cada punto, un círculo.
  // El paso entre puntos (px de la escena) para que, abajo a la derecha, ningún punto quede sobre el disco ni a menos
  // de HOLGURA_DISCO_PX de su borde: empieza por el de fig.alto y encoge lo justo.
  function pasoSinTocarDisco(p, altoPx) {
    const cx = DC[0] * ESCENA_PX.alto, cy = DC[1] * ESCENA_PX.alto, minimo = DR * ESCENA_PX.alto + BRAILLE.HOLGURA_DISCO_PX;
    const alto = p.length, ancho = p[0].length;
    let paso = altoPx / alto;
    for (let n = 0; n < BRAILLE.MAX_ENCOGIDOS; n++, paso *= BRAILLE.ENCOGE) {
      const x0 = ESCENA_PX.ancho - ancho * paso - MARGEN_KAIJU_PX.derecha, y0 = ESCENA_PX.alto - alto * paso - MARGEN_KAIJU_PX.abajo;
      const toca = p.some((f, y) => f.some((v, x) => v && Math.hypot(x0 + (x + 0.5) * paso - cx, y0 + (y + 0.5) * paso - cy) < minimo));
      if (!toca) break;
    }
    return paso;
  }
  function ponerBraille(k, caja, fig) {
    const p = contornoPuntos(puntosBraille(fig.arte), fig.abiertaAbajo);
    if (fig.sello) ponerSello(p, fig.sello);
    const alto = p.length, ancho = p[0].length, paso = pasoSinTocarDisco(p, fig.alto), r = BRAILLE.PUNTO_RADIO;
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", `0 0 ${ancho} ${alto}`);
    svg.setAttribute("width", ancho * paso);
    svg.setAttribute("height", alto * paso);
    for (let renglon = 0; renglon * BRAILLE.ALTO < alto; renglon++) {
      let d = "";
      for (let y = renglon * BRAILLE.ALTO; y < (renglon + 1) * BRAILLE.ALTO; y++) {
        for (let x = 0; x < ancho; x++) if (p[y][x]) d += `M${x + 0.5 - r} ${y + 0.5}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`;
      }
      if (!d) continue;
      const trazo = document.createElementNS(SVG_NS, "path");
      trazo.setAttribute("d", d);
      trazo.style.setProperty("--r", renglon);
      svg.appendChild(trazo);
    }
    k.appendChild(svg);
    caja.style.left = ESCENA_PX.ancho - ancho * paso - MARGEN_KAIJU_PX.derecha + "px";
    caja.style.top = ESCENA_PX.alto - alto * paso - MARGEN_KAIJU_PX.abajo + "px";
    caja.style.setProperty("--ks", 1);
  }

  // Opciones › Interfaz › Disco › Figura: una fija o, al azar, una cada vez que se abre la app.
  let figuraElegida = prefs.figura in FIGURAS ? prefs.figura : FIGURA_AL_AZAR;
  function ponerFigura() {
    const claves = Object.keys(FIGURAS);
    const clave = figuraElegida === FIGURA_AL_AZAR ? claves[Math.floor(Math.random() * claves.length)] : figuraElegida;
    const k = $("kaiju"), caja = $("kaijuBox");
    k.textContent = "";
    k.dataset.figura = clave;
    if (clave === "dragon") ponerDragon(k, caja);
    else ponerBraille(k, caja, FIGURAS[clave]);
  }
  ponerFigura();
  $("figura").value = figuraElegida;
  $("figura").addEventListener("change", (e) => {
    figuraElegida = e.target.value;
    prefs.figura = figuraElegida;
    guardarPrefs();
    ponerFigura();
  });
  // Teclea el texto en el elemento, letra a letra con un cursor al final (sin movimiento reducido, de golpe).
  // `ritmo`: { MS_POR_LETRA, MAX_MS }.
  const tecleos = new WeakMap();
  window.teclear = (el, texto) => teclear(el, texto);   // también la tecla «Crear perfil nuevo» del EQ (peq.js)
  // Devuelve cuánto dura (ms; 0 si va de golpe).
  function teclear(el, texto, ritmo = TECLEO) {
    cancelAnimationFrame(tecleos.get(el));
    el.dataset.texto = texto;
    const letras = [...texto];
    if (still || !letras.length) { el.textContent = texto; return 0; }
    const dura = Math.min(ritmo.MAX_MS, letras.length * ritmo.MS_POR_LETRA), desde = performance.now();
    const cursor = document.createElement("span");
    cursor.className = "cursor";
    cursor.textContent = TECLEO.CURSOR;
    const paso = (ahora) => {
      const n = Math.min(letras.length, Math.ceil(((ahora - desde) / dura) * letras.length));
      el.textContent = letras.slice(0, n).join("");
      if (n < letras.length) {
        el.append(cursor);
        tecleos.set(el, requestAnimationFrame(paso));
      }
    };
    tecleos.set(el, requestAnimationFrame(paso));
    return dura;
  }
  // Descifra el texto en el elemento: lo resuelto crece de izquierda a derecha y delante va una ventana de símbolos
  // (.clave). Lo que no cambia respecto a lo anterior (mismo artista y álbum) se queda quieto: solo se descifra
  // desde la primera letra distinta. Comparte con `teclear` el registro de animaciones: una nueva corta la anterior.
  function descifrar(el, texto) {
    cancelAnimationFrame(tecleos.get(el));
    const antes = [...(el.dataset.texto || "")];
    el.dataset.texto = texto;
    const letras = [...texto];
    let igual = 0;
    while (igual < letras.length && letras[igual] === antes[igual]) igual++;
    const faltan = letras.length - igual;
    // sin letras nuevas también va de golpe: vacío, o el principio de lo anterior («A feat. B» → «A»)
    if (still || !faltan) { el.textContent = texto; return; }
    const dura = Math.min(DESCIFRADO.MAX_MS, faltan * DESCIFRADO.MS_POR_LETRA), desde = performance.now();
    const clave = document.createElement("span");
    clave.className = "clave";
    let cambio = -Infinity;
    const paso = (ahora) => {
      const n = igual + Math.max(0, Math.min(faltan, Math.floor(((ahora - desde) / dura) * faltan)));
      el.textContent = letras.slice(0, n).join("");
      if (n >= letras.length) return;
      if (ahora - cambio >= DESCIFRADO.CAMBIO_MS) {
        cambio = ahora;
        clave.textContent = letras.slice(n, n + DESCIFRADO.VENTANA)
          .map((c) => (c === " " ? c : DESCIFRADO.GLIFOS[Math.floor(Math.random() * DESCIFRADO.GLIFOS.length)])).join("");
      }
      el.append(clave);
      tecleos.set(el, requestAnimationFrame(paso));
    };
    tecleos.set(el, requestAnimationFrame(paso));
  }
  let rugidoHasta = 0;
  function animar(clase, ms) {
    const k = $("kaiju");
    k.classList.remove("roar", "nod");
    void k.offsetWidth;
    k.classList.add(clase);
    setTimeout(() => k.classList.remove(clase), ms);
  }
  const rugir = () => {
    const ahora = performance.now();
    if (ahora < rugidoHasta) return;
    rugidoHasta = ahora + RUGIDO_PAUSA_MS;
    animar("roar", RUGIDO_MS);
  };
  const asentir = () => animar("nod", ASENTIR_MS);

  // ================================================================ iluminación y recorrido

  const dB = (a) => (a > SILENCIO_AMPLITUD ? DB_POR_DECADA * Math.log10(a) : SILENCIO_DB);
  const pos = (db) => Math.max(0, Math.min(1, (db + MEDIDOR_RANGO_DB) / MEDIDOR_RANGO_DB)) ** 2;     // con más sitio arriba
  const picosLuz = [0, 0];
  const picoLuz = () => Math.max(picosLuz[0], picosLuz[1]);
  let segundos = new Map();   // segundo de la pista -> { v, clip }

  const posActual = () => {
    if (estadoRepro !== "reproduciendo") return posBase;
    return Math.min(durActual || Infinity, posBase + (performance.now() - posT) / MS_POR_SEGUNDO);
  };

  // Niveles de lo que se entrega al DAC: pico y RMS desde la lectura anterior.
  let leyendo = false;
  async function leerNiveles() {
    if (leyendo || estadoRepro !== "reproduciendo") return;
    leyendo = true;
    try {
      recibir(await invoke("niveles"));
    } catch (_) { /* motor ocupado: ya llegará */ }
    leyendo = false;
  }
  window.mientrasVisible(leerNiveles, NIVELES_MS);

  function recibir(n) {
    if (!Array.isArray(n)) return;
    // La luz conserva la caída independiente de cada canal. La onda usa los RMS originales.
    const [, , rmsIzq, rmsDer] = n;
    let clip = false;
    for (let c = 0; c < picosLuz.length; c++) {
      const pico = Math.min(AMPLITUD_MAX, Math.max(0, n[c] || 0));
      const anterior = picosLuz[c];
      picosLuz[c] = pico >= anterior ? pico : anterior + (pico - anterior) * PICO_BAJA;
      if (pico >= AMPLITUD_RECORTE) clip = true;
    }
    const s = Math.floor(posActual());
    const prev = segundos.get(s) || { v: 0, clip: false };
    const v = pos(dB(Math.max(rmsIzq || 0, rmsDer || 0)));
    segundos.set(s, { v: Math.max(prev.v, v), clip: prev.clip || clip });
    if (clip) rugir();
  }

  const PAL = {};
  let quietosPintados = false, parpadeoVisto = null;
  let lienzoRecorrido = null;
  function leerPaleta() {
    PAL.a = css("--a");
    PAL.hot = css("--hot");
    PAL.disco = tonoDelDisco();   // en el reposo, la barra y la figura van en él: más pálido que el acento
    document.body.style.setProperty("--tono-disco", PAL.disco);
    quietosPintados = false;
  }
  function medirRecorrido() {
    quietosPintados = false;
    const c = $("cvSpine"), d = Math.min(DPR_MAX, window.devicePixelRatio || 1);
    const W = c.clientWidth, H = c.clientHeight;
    if (!W || !H) {
      lienzoRecorrido = null;
      return;
    }
    c.width = Math.round(W * d);
    c.height = Math.round(H * d);
    const g = c.getContext("2d");
    g.setTransform(d, 0, 0, d, 0, 0);
    lienzoRecorrido = { g, W, H };
  }
  const R = (g, x, y, w, h) => g.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h));

  // Recorrido «MS-DOS con el hilo grabado», en
  // el color de acento (o en blanco, Opciones › «Barra de avance en blanco»): la barra [████▒░░░] de MS-DOS y, por dentro de los bloques
  // llenos, el hilo vivo rayado en negro, que ondula con el nivel real de cada
  // segundo que ya sonó (medido al sonar) y se aplana en pausa. Las celdas
  // donde se llegó a 0 dBFS salen en rojo. Detrás del «]», el cursor parpadea.
  let barraBlanca = prefs.barraBlanca === true;
  let arrastreRec = null;   // arrastre del recorrido (más abajo)
  let vidaHilo = 0;         // 1 sonando; cae a 0 en pausa (el hilo se aplana)
  // Geometría compartida por el dibujo y el arrastre.
  const geoRec = (W) => {
    const xa = RECORRIDO.X0_PX, n = Math.max(RECORRIDO.MIN_CELDAS, Math.floor((W - xa - RECORRIDO.MARGEN_DER_PX) / CELDA));
    return { xa, n, xb: xa + n * CELDA };
  };
  function nivelEn(t) {
    const a = segundos.get(Math.floor(t)), b = segundos.get(Math.floor(t) + 1);
    if (!a && !b) return -1;
    const va = a ? a.v : b.v, vb = b ? b.v : va, k = t - Math.floor(t);
    return va + (vb - va) * k;
  }
  // `lienzo`: el del transporte o, en el reposo, el de la barra ampliada. Devuelve dónde quedó cada cosa (para el título del reposo).
  function pintarRecorrido(t, lienzo = lienzoRecorrido) {
    if (!lienzo) return null;
    const { g, W, H } = lienzo;
    g.clearRect(0, 0, W, H);
    const { xa, n, xb } = geoRec(W);
    const d = durActual, vivo = estadoRepro !== "detenido" && d > 0, hecho = vivo ? Math.min(posActual(), d) : 0;
    const frac = vivo ? (arrastreRec ? arrastreRec.frac : hecho / d) : 0;
    const Q = RECORRIDO;
    const ahora = t / MS_POR_SEGUNDO;   // (el mismo instante con el que el bucle decide si hace falta repintar)
    vidaHilo = estadoRepro === "reproduciendo" ? Math.min(1, vidaHilo + Q.VIDA_SUBE) : Math.max(0, vidaHilo - Q.VIDA_BAJA);
    const tinta = barraBlanca ? Q.TINTA_BLANCA : barraReposo ? PAL.disco : PAL.a;
    const hb = Math.max(Q.ALTO_MIN_PX, Math.round(H * Q.ALTO)), y0 = Math.round((H - hb) / 2), lleno = frac * n;
    const corchete = (x, abre) => { g.fillStyle = tinta; R(g, x, y0 - 2, 1, hb + 4); R(g, abre ? x : x - 1, y0 - 2, 2, 1); R(g, abre ? x : x - 1, y0 + hb + 1, 2, 1); };
    corchete(xa - Q.CORCHETE_IZQ_PX, true);
    g.beginPath();
    for (let k = 0; k < n; k++) {
      const x = xa + k * CELDA;
      if (vivo && k + 1 <= lleno) {
        let clip = false;
        for (let t = Math.floor((k / n) * d); t < Math.max(Math.ceil(((k + 1) / n) * d), Math.floor((k / n) * d) + 1); t++) { const s = segundos.get(t); if (s && s.clip) clip = true; }
        g.fillStyle = clip ? PAL.hot : tinta;
        R(g, x, y0, CELDA, hb);
      } else if (vivo && k < lleno) {
        g.fillStyle = tinta;
        for (let yy = y0; yy < y0 + hb; yy++) for (let xx = x + (yy & 1); xx < x + CELDA; xx += 2) R(g, xx, yy, 1, 1);
      } else {
        // lo que falta: la trama tenue, en un solo trazado (cientos de puntos)
        for (let yy = y0; yy < y0 + hb; yy += 2) for (let xx = x + ((yy >> 1) & 1) * 2; xx < x + CELDA; xx += 4) g.rect(xx, yy, 1, 1);
      }
    }
    g.fillStyle = tinta;
    g.globalAlpha = Q.ALFA_TRAMA;
    g.fill();
    g.globalAlpha = 1;
    // el hilo, grabado en negro dentro de lo lleno
    const fx = xa + Math.floor(lleno) * CELDA;
    if (vivo && fx > xa) {
      const mid = y0 + Math.floor(hb / 2), amp = Math.floor(hb / 2) - 2, fase = still ? 0 : ahora * Q.HILO_FASE;
      const yEn = (x) => {
        const v = nivelEn(((x - xa) / (xb - xa)) * d);
        const nivel = v < 0 ? Q.HILO_SIN_NIVEL : Math.min(1, v * Q.HILO_GANANCIA);
        const cerca = Math.min(1, (fx - x) / Q.HILO_CERCA_PX + Q.HILO_CERCA_MIN);
        const y = mid + Math.round((Math.sin(x * Q.HILO_ONDA - fase) * (1 + nivel * (amp - 1)) + Math.sin(x * Q.HILO_ONDA_LENTA + fase * Q.HILO_FASE_LENTA) * Q.HILO_AMP_LENTA) * vidaHilo * cerca);
        return Math.max(y0 + 1, Math.min(y0 + hb - 2, y));
      };
      g.fillStyle = Q.HILO;
      let py = yEn(xa);
      for (let x = xa; x < fx; x++) { const y = yEn(x); R(g, x, Math.min(y, py), 1, Math.abs(y - py) + 1); py = y; }
    }
    corchete(xb + Q.CORCHETE_DER_PX, false);
    if (still || ahora % 1 < Q.CURSOR_ENCENDIDO) { g.fillStyle = tinta; R(g, xb + Q.CURSOR_X_PX, y0 + hb - Q.CURSOR_ALTO_PX, Q.CURSOR_ANCHO_PX, Q.CURSOR_ALTO_PX); }
    return { izq: xa - Q.CORCHETE_IZQ_PX, der: xb + Q.CORCHETE_DER_PX, y0, hb };
  }
  // El recorrido se arrastra como un deslizador: el cabezal sigue al puntero,
  // el aviso dice a qué tiempo irá y la búsqueda se hace al soltar.
  const fracRecorrido = (e) => {
    const r = $("cvSpine").getBoundingClientRect(), { xa, xb } = geoRec(r.width);
    return Math.max(0, Math.min(RECORRIDO.FRACCION_MAX, (e.clientX - r.left - xa) / (xb - xa)));
  };
  const cvRec = $("cvSpine");
  cvRec.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || estadoRepro === "detenido" || !(durActual > 0)) return;
    arrastreRec = { frac: fracRecorrido(e), id: e.pointerId };
    activarGiro();
    try { cvRec.setPointerCapture(e.pointerId); } catch (_) { /* sin captura */ }
    cvRec.classList.add("arrastrando");
    avisar(`Ir a ${tiempo(arrastreRec.frac * durActual)} / ${tiempo(durActual)}`);
    e.preventDefault();
  });
  cvRec.addEventListener("pointermove", (e) => {
    if (!arrastreRec || e.pointerId !== arrastreRec.id) return;
    arrastreRec.frac = fracRecorrido(e);
    avisar(`Ir a ${tiempo(arrastreRec.frac * durActual)} / ${tiempo(durActual)}`);
  });
  const soltarRec = (e, cancelar) => {
    if (!arrastreRec || e.pointerId !== arrastreRec.id) return;
    const frac = arrastreRec.frac;
    arrastreRec = null;
    cvRec.classList.remove("arrastrando");
    if (cancelar) return;
    const barra = $("barra");
    barra.value = String(Math.round(frac * PASOS_BARRA));
    barra.dispatchEvent(new Event("change"));
    posBase = frac * durActual;
    posT = performance.now();
    avisar(`Ir a ${tiempo(frac * durActual)}`);
  };
  cvRec.addEventListener("pointerup", (e) => soltarRec(e, false));
  cvRec.addEventListener("pointercancel", (e) => soltarRec(e, true));

  // Lectura: el pico reciente en dB, o el aviso si llega a 0 dBFS.
  // ---------- bucles del recorrido y del disco ----------

  // Oculta o minimizada, los dos bucles se paran del todo (WebView2 a veces sigue dando cuadros) y vuelven
  // a arrancar con «ventana-visible».
  let ultimo = performance.now(), cuadroVivo = true;
  function cuadro(ahora) {
    if (!window.ventanaVisible()) { cuadroVivo = false; return; }
    // Tras apagarse la luz y aplanarse el hilo basta con mantener el parpadeo a baja frecuencia.
    const tranquilo = !arrastreRec && estadoRepro !== "reproduciendo" && picoLuz() === 0 && vidaHilo === 0;
    if (tranquilo || still) setTimeout(() => requestAnimationFrame(cuadro), still ? CUADRO_MS.esperaReducida : CUADRO_MS.reposo);
    else requestAnimationFrame(cuadro);
    if (ahora - ultimo < (still ? CUADRO_MS.reducido : CUADRO_MS.normal)) return;
    const dt = Math.min(DT_MAX_S, (ahora - ultimo) / MS_POR_SEGUNDO);
    ultimo = ahora;
    if (estadoRepro !== "reproduciendo" && picoLuz() > 0) {
      const caida = Math.pow(CAIDA_EN_SILENCIO, dt);
      for (let c = 0; c < picosLuz.length; c++) picosLuz[c] *= caida;
      if (pos(dB(picoLuz())) === 0) picosLuz.fill(0);
    }
    // Parado: solo hace falta repintar cuando parpadea el cursor del recorrido (o al arrastrarlo).
    const parado = estadoRepro === "detenido" && tranquilo;
    const parpadeo = still || (ahora / MS_POR_SEGUNDO) % 1 < RECORRIDO.CURSOR_ENCENDIDO;
    if (barraReposo) pintarBarraReposo(ahora);   // (la del transporte no se ve: se repinta al despertar)
    else if (!parado || !quietosPintados || parpadeo !== parpadeoVisto) {
      pintarRecorrido(ahora);
      quietosPintados = parado;
      parpadeoVisto = parpadeo;
    }
  }
  // ---------- giro del disco ----------
  // Mientras suena gira a las rpm de Opciones; al pausar o parar frena (FRENADO_S) y al sonar arranca (ARRANQUE_S),
  // como un tocadiscos, y se queda donde esté.
  // Al arrastrar la barra de avance, gira adelante o atrás lo que giraría sonando ese
  // trozo de pista (soltarlo quieto = disco quieto, como sujetar el vinilo).
  // Si el arrastre es muy rápido, el disco lo alcanza a 40° por cuadro como mucho
  // (más rápido parecería girar al revés) y el atraso de más de dos vueltas se descarta.
  let giroRpm = prefs.rpm >= 0 && prefs.rpm <= RPM_MAX ? Number(prefs.rpm) : RPM_POR_DEFECTO;
  let angMeta = 0, angDisco = 0, angPintado = NaN, fracGiro = null, ultimoGiro = performance.now();
  let velGiro = 0;   // grados por segundo, ahora mismo
  let giroVivo = true;
  function girarDisco(ahora) {
    if (!window.ventanaVisible()) { giroVivo = false; return; }
    if (still || (!arrastreRec && estadoRepro !== "reproduciendo" && velGiro === 0 && Math.abs(angMeta - angDisco) < GIRO.QUIETO_GRADOS)) {
      giroVivo = false;
      fracGiro = null;
      return;
    }
    requestAnimationFrame(girarDisco);
    const dt = Math.min(GIRO.DT_MAX_S, (ahora - ultimoGiro) / MS_POR_SEGUNDO), vel = giroRpm * GRADOS_POR_RPM_S;
    ultimoGiro = ahora;
    if (arrastreRec) {
      if (fracGiro != null && durActual > 0) angMeta += (arrastreRec.frac - fracGiro) * durActual * vel;
      fracGiro = arrastreRec.frac;
      velGiro = 0;   // sujeto con la mano: al soltarlo, arranca
    } else {
      fracGiro = null;
      const meta = estadoRepro === "reproduciendo" ? vel : 0;
      const rampa = (Math.max(vel, velGiro) / (meta > velGiro ? GIRO.ARRANQUE_S : GIRO.FRENADO_S)) * dt;
      velGiro = meta > velGiro ? Math.min(meta, velGiro + rampa) : Math.max(meta, velGiro - rampa);
      angMeta += dt * velGiro;
    }
    let d = angMeta - angDisco;
    if (Math.abs(d) > GIRO.VUELTAS_ATRASO * GRADOS_VUELTA) {
      const salto = Math.sign(d) * Math.floor((Math.abs(d) - GRADOS_VUELTA) / GRADOS_VUELTA) * GRADOS_VUELTA;
      angDisco += salto;
      d -= salto;
    }
    angDisco += Math.max(-GIRO.MAX_POR_CUADRO, Math.min(GIRO.MAX_POR_CUADRO, d));
    // los dos en la misma vuelta para que los números no crezcan sin fin
    const resto = angMeta - angDisco;
    angDisco %= GRADOS_VUELTA;
    angMeta = angDisco + resto;
    if (Math.abs(angDisco - angPintado) < GIRO.QUIETO_GRADOS) return;
    angPintado = angDisco;
    $("disc").style.transform = `rotate(${angDisco.toFixed(2)}deg)`;
  }
  requestAnimationFrame(girarDisco);
  function activarGiro() {
    if (!still && !giroVivo && window.ventanaVisible()) {
      giroVivo = true;
      ultimoGiro = performance.now();
      requestAnimationFrame(girarDisco);
    }
  }
  window.addEventListener("ventana-visible", () => {
    if (!cuadroVivo) { cuadroVivo = true; ultimo = performance.now(); requestAnimationFrame(cuadro); }
    activarGiro();
  });
  function velocidadDisco(v, guardar) {
    let n = Math.round(Number(v) * DECIMAS) / DECIMAS;
    if (!(n >= 0)) n = RPM_POR_DEFECTO;
    n = Math.min(RPM_MAX, n);
    giroRpm = n;
    $("disco-rpm").value = n;
    if (document.activeElement !== $("disco-rpm-n")) $("disco-rpm-n").value = n;
    if (guardar) {
      prefs.rpm = n;
      guardarPrefs();
    }
  }
  $("disco-rpm").addEventListener("input", (e) => {
    velocidadDisco(e.target.value, true);
    $("disco-rpm-n").value = giroRpm;
  });
  $("disco-rpm-n").addEventListener("input", (e) => { if (e.target.value !== "") velocidadDisco(e.target.value, true); });
  $("disco-rpm-n").addEventListener("change", (e) => {
    velocidadDisco(e.target.value === "" ? giroRpm : e.target.value, true);
    e.target.value = giroRpm;
  });
  velocidadDisco(giroRpm, false);

  window.mientrasVisible(() => {
    if (vistaActual !== "ahora") return;
    cajaDisco.style.setProperty("--lvl", pos(dB(picoLuz())).toFixed(2));
  }, ILUMINACION_MS);

  // ================================================================ color, paleta y tamaño del texto

  let tema = TEMAS.includes(prefs.tema) ? prefs.tema : "CENIZA";
  // Ceniza (o una portada en blanco y negro): disco casi sin color, en grises cálidos.
  const enGris = () => (portadaGris && modoColor === "portada") || (tonoVisto == null && tema === "CENIZA");
  let modoColor = ["portada", "libre", "tema"].includes(prefs.color) ? prefs.color : "portada";
  let tonoLibre = prefs.tono >= 0 && prefs.tono < GRADOS_VUELTA ? Number(prefs.tono) : TONO_POR_DEFECTO;
  let tonoVisto = null, temporizadorTono = 0;
  // Con la portada: solo colores fuertes y oscuros (nada de pasteles). Sin marcar, como siempre.
  let fuerte = prefs.fuerte === true;

  // Tono dominante de la portada: el de más peso (saturación × brillo).
  // Portada en blanco y negro (o casi): si muy pocos puntos tienen color de verdad, no se inventa un tono
  // a partir de ellos (salían rosas y verdes agua, pastel); la interfaz va en grises algo cálidos.
  let portadaGris = false;
  // Devuelve {tono, gris} de la portada dibujada en `g` (n × n).
  function medirTono(g, n) {
    const d = g.getImageData(0, 0, n, n).data;
    // Dos recuentos a la vez: el normal (saturación × brillo²) y el de «fuertes» (saturación³ × brillo, solo
    // colores intensos). Si la portada no tiene colores intensos (un rosa claro, por ejemplo) se usa el normal;
    // antes salía «sin tono» y la interfaz caía a los colores del tema (el verde de ST3).
    const H = () => ({ w: new Float32Array(SECTORES_PORTADA), sx: new Float32Array(SECTORES_PORTADA), sy: new Float32Array(SECTORES_PORTADA), t: 0 });
    const nor = H(), fue = H();
    const sumar = (o, h, wt) => {
      const k = (h / SECTOR_TONO_GRADOS) | 0;
      o.w[k] += wt;
      o.sx[k] += Math.cos((h * Math.PI) / (GRADOS_VUELTA / 2)) * wt;
      o.sy[k] += Math.sin((h * Math.PI) / (GRADOS_VUELTA / 2)) * wt;
      o.t++;
    };
    let conColor = 0;
    const K = COLOR_PORTADA;
    for (let i = 0; i < d.length; i += CANALES_RGBA) {
      const r = d[i], g = d[i + 1], b = d[i + 2], mx = Math.max(r, g, b), mn = Math.min(r, g, b), v = mx / CANAL_MAX, sat = mx ? (mx - mn) / mx : 0;
      if (sat >= K.SATURACION_MIN && v >= K.BRILLO_MIN && mx - mn >= K.DIFERENCIA_MIN) conColor++;
      if (sat < K.SATURACION_MIN || v < K.BRILLO_MIN || mx === mn) continue;
      const h = tonoRgb(r, g, b, mx, mn);
      sumar(nor, h, sat * v * v);
      if (sat >= K.SATURACION_FUERTE) sumar(fue, h, sat * sat * sat * v);
    }
    const total = d.length / CANALES_RGBA;
    if (conColor < total * K.PARTE_CON_COLOR) return { tono: TONO_GRIS, gris: true };
    // «Fuertes»: solo si hay bastantes puntos intensos (un 2 % de la portada); si no, el tono normal (luego se oscurece igual).
    const o = fuerte && fue.t >= total * K.PARTE_FUERTE ? fue : nor;
    let mejor = 0;
    for (let k = 1; k < SECTORES_PORTADA; k++) if (o.w[k] > o.w[mejor]) mejor = k;
    const tono = o.w[mejor] ? Math.round(((Math.atan2(o.sy[mejor], o.sx[mejor]) * (GRADOS_VUELTA / 2)) / Math.PI + GRADOS_VUELTA) % GRADOS_VUELTA) : TONO_GRIS;
    return { tono, gris: false };
  }

  // Con «color de la portada», la interfaz va del color del álbum que tienes delante (al abrirlo, aunque suene otro
  // disco) y, fuera de él (biblioteca, EQ), del color del disco que suena. Sin nada sonando se queda como está.
  const SIN_CAMBIO = Symbol("sin cambio");   // el tono aún se está midiendo: el color no se toca
  const enAlbum = () => vistaActual === "ahora" || abriendo != null;
  // El de la portada del álbum de la pantalla (el lienzo #cover), que queda guardado para ese álbum.
  function tonoAlbumVisto() {
    const t = portadaReal ? medirTono(gPortada, lienzoPortada.width) : null;
    if (porClave.has(claveEnLienzo)) tonosAlbum.set(claveEnLienzo, t);
    return t;
  }
  // El del disco que suena, si ya se midió; si no, se mide aparte (sin tocar la pantalla del álbum) y el color le sigue.
  const midiendoAparte = new Set();
  function tonoAlbumQueSuena(clave) {
    if (tonosAlbum.has(clave)) return tonosAlbum.get(clave);
    const a = porClave.get(clave);
    if (a && !midiendoAparte.has(clave)) {
      midiendoAparte.add(clave);
      imagenPortada(a).catch(() => null).then((img) => {
        midiendoAparte.delete(clave);
        if (porClave.get(clave) !== a) return;
        if (img) dibujarImagen(gOtraPortada, img, lienzoOtraPortada.width);
        tonosAlbum.set(clave, img ? medirTono(gOtraPortada, lienzoOtraPortada.width) : null);
        seguirColor(true);
      });
    }
    return SIN_CAMBIO;
  }
  // {tono, gris}; null: los colores del tema.
  function tonoDestino() {
    if (modoColor === "libre") return { tono: tonoLibre, gris: false };
    if (modoColor !== "portada") return null;
    const suena = sonandoId != null && !externa ? claveDePista.get(sonandoId) : null;
    return enAlbum() || !suena ? tonoAlbumVisto() : tonoAlbumQueSuena(suena);
  }
  // (con una transición a medias, aún no)
  const esElColorPuesto = (d) => !temporizadorTono && (d == null ? tonoVisto == null : tonoVisto === d.tono && portadaGris === d.gris);
  // Al entrar o salir del álbum, o al cambiar de pista fuera de él: el color que toca, solo si cambia.
  function seguirColor(animado) {
    if (modoColor !== "portada") return;
    // el álbum que se abre aún espera su carátula: el color lo pone ella al llegar (ponerPortada)
    if (enAlbum() && (preparando || portadaDe !== claveVista)) return;
    const d = tonoDestino();
    if (d !== SIN_CAMBIO && !esElColorPuesto(d)) aplicarColor(animado, d);
  }
  // Del tono salen el disco, los campos y un segundo color que contraste
  // (los azules se aclaran para que se lean sobre negro).
  const aclarar = (h) => AZUL_ACLARA * Math.max(0, 1 - Math.abs(h - AZUL_CENTRO) / AZUL_ANCHO);
  // `sinDisco`: en los pasos intermedios de la transición de color solo cambia la interfaz; el disco se repinta al
  // final (repintarlo en cada paso bloqueaba la ventana medio segundo).
  function ponerAcento(h, sinDisco) {
    const st = document.body.style, h2 = (h + TONO_CONTRASTE) % GRADOS_VUELTA;
    // «Fuertes y oscuros» (solo con la portada): saturados y más bajos de luz, sin llegar a no leerse sobre negro.
    const f = fuerte && modoColor === "portada";
    if (portadaGris && modoColor === "portada") {
      // portada en blanco y negro: grises algo cálidos (más oscuros con «fuertes y oscuros»), sin segundo tono de color
      const gris = (v, [s, l, lFuerte]) => st.setProperty(v, `hsl(${h} ${s}% ${f ? lFuerte : l}%)`);
      gris("--a", ACENTO.gris.a);
      gris("--field", ACENTO.gris.field);
      gris("--b", ACENTO.gris.b);
    } else {
      const c = f ? ACENTO.fuerte : ACENTO.normal;
      st.setProperty("--a", `hsl(${h} ${c.a[0]}% ${c.a[1] + aclarar(h)}%)`);
      st.setProperty("--field", `hsl(${h} ${c.field[0]}% ${c.field[1] + aclarar(h) / 2}%)`);
      st.setProperty("--b", `hsl(${h2} ${c.b[0]}% ${c.b[1] + aclarar(h2)}%)`);
    }
    tonoVisto = h;
    leerPaleta();
    if (!sinDisco) discoConElColor();
  }
  function quitarAcento() {
    for (const v of ["--a", "--b", "--field"]) document.body.style.removeProperty(v);
    tonoVisto = null;
    leerPaleta();
    discoConElColor();
  }
  // El disco solo se ve en el álbum: fuera de él no se repinta ahora, sino al volver (pintarAhora compara discoDe).
  function discoConElColor() {
    if (enAlbum()) pintarDisco();
    else discoDe = null;
  }
  function aplicarColor(animado, destino = tonoDestino()) {
    for (const [id, m] of [["col-portada", "portada"], ["col-libre", "libre"], ["col-tema", "tema"]]) $(id).setAttribute("aria-pressed", String(modoColor === m));
    $("btn-tema").hidden = modoColor !== "tema";
    $("col-fuerte-l").hidden = modoColor !== "portada";
    $("col-fuerte").checked = fuerte;
    $("tono").hidden = modoColor !== "libre";
    $("tono").value = tonoLibre;
    if (destino === SIN_CAMBIO) return;
    clearInterval(temporizadorTono);
    temporizadorTono = 0;
    portadaGris = destino != null && destino.gris;
    if (destino == null) return quitarAcento();
    const hasta = destino.tono;
    if (!animado || still || tonoVisto === null) return ponerAcento(hasta);
    // por el camino más corto del círculo de tonos
    const media = GRADOS_VUELTA / 2, desde = tonoVisto, dif = ((hasta - desde + GRADOS_VUELTA + media) % GRADOS_VUELTA) - media;
    const { PASOS, PASO_MS } = TRANSICION_COLOR;
    let k = 0;
    temporizadorTono = setInterval(() => {
      k++;
      ponerAcento(Math.round((desde + (dif * k) / PASOS + GRADOS_VUELTA) % GRADOS_VUELTA), k < PASOS);
      if (k < PASOS) return;
      clearInterval(temporizadorTono);
      temporizadorTono = 0;
    }, PASO_MS);
  }
  function elegirModoColor(m) {
    modoColor = m;
    prefs.color = m;
    guardarPrefs();
    aplicarColor(true);
  }
  function siguienteTema() {
    if (modoColor === "tema") tema = TEMAS[(TEMAS.indexOf(tema) + 1) % TEMAS.length];
    prefs.tema = tema;
    document.body.dataset.theme = tema;
    $("nombre-tema").textContent = NOMBRE_TEMA[tema];
    elegirModoColor("tema");
    avisar(`Paleta ${NOMBRE_TEMA[tema]}`);
  }
  $("col-portada").addEventListener("click", () => elegirModoColor("portada"));
  $("col-libre").addEventListener("click", () => elegirModoColor("libre"));
  $("col-tema").addEventListener("click", () => elegirModoColor("tema"));
  $("btn-tema").addEventListener("click", siguienteTema);
  $("barra-blanca").checked = barraBlanca;
  $("barra-blanca").addEventListener("change", (e) => {
    barraBlanca = e.target.checked;
    quietosPintados = false;
    prefs.barraBlanca = barraBlanca;
    guardarPrefs();
  });
  $("otros-nombres").checked = otrosSoloNombres;
  $("otros-nombres").addEventListener("change", (e) => {
    otrosSoloNombres = e.target.checked;
    prefs.otrosSoloNombres = otrosSoloNombres;
    guardarPrefs();
    pintarAhora();
  });
  $("col-fuerte").addEventListener("change", (e) => {
    fuerte = e.target.checked;
    prefs.fuerte = fuerte;
    guardarPrefs();
    tonosAlbum.clear();
    tonoVisto = null;
    aplicarColor(false);
  });
  $("tono").addEventListener("input", (e) => {
    tonoLibre = Number(e.target.value);
    prefs.tono = tonoLibre;
    guardarPrefs();
    if (modoColor === "libre") {
      clearInterval(temporizadorTono);
      ponerAcento(tonoLibre);
    }
  });
  // tamaño del disco (Opciones): escala toda la caja del disco y el kaiju, en % (60–140)
  function tamanoDisco(pct, guardar) {
    const { min, max, paso, porDefecto } = DISCO_PCT;
    const n = Math.max(min, Math.min(max, Math.round(Number(pct) / paso) * paso || porDefecto));
    $("artbox").style.setProperty("--disco", (n / POR_CIENTO).toFixed(2));
    $("disco-tam").value = n;
    $("disco-tam-v").textContent = n + " %";
    if (guardar) {
      prefs.disco = n;
      guardarPrefs();
    }
  }
  $("disco-tam").addEventListener("input", (e) => tamanoDisco(e.target.value, true));
  function tamanoTexto(d) {
    const actual = parseFloat(getComputedStyle(win).fontSize), n = Math.max(TEXTO_PX.min, Math.min(TEXTO_PX.max, actual + d * TEXTO_PX.paso));
    win.style.setProperty("--fs", n + "px");
    prefs.fs = n;
    guardarPrefs();
    fitArt();
    medirRecorrido();
    avisar(`Texto ${n} px`);
  }
  $("btn-texto-menos").addEventListener("click", () => tamanoTexto(-1));
  $("btn-texto-mas").addEventListener("click", () => tamanoTexto(1));

  // ================================================================ teclado

  function pulsar(b) {
    if (!b || b.disabled) return;
    if (b.classList.contains("key")) {
      b.classList.add("down");
      setTimeout(() => b.classList.remove("down"), TECLA_HUNDIDA_MS);
    }
    b.click();
  }
  // Saltos con las flechas: se acumulan mientras la búsqueda anterior no ha
  // terminado, para que mantener la tecla no encole decenas de búsquedas.
  let saltoDestino = null, saltando = false;
  async function saltar(delta) {
    if (estadoRepro === "detenido" || !durActual) return;
    saltoDestino = Math.max(0, Math.min(durActual - 0.5, (saltoDestino ?? posActual()) + delta));
    posBase = saltoDestino;
    posT = performance.now();
    if (window.pintarReloj) window.pintarReloj(saltoDestino, durActual);
    if (saltando) return;
    saltando = true;
    try {
      while (saltoDestino != null) {
        const t = saltoDestino;
        await invoke("buscar", { segundos: t });
        if (saltoDestino === t) saltoDestino = null;
      }
      window.sondearYa();
    } catch (err) {
      saltoDestino = null;
    } finally {
      saltando = false;
    }
  }

  document.addEventListener("keydown", (e) => {
    if (document.querySelector("dialog[open]")) return;
    const enCampo = /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName) && e.target.type !== "checkbox" && e.target.type !== "radio" && e.target.type !== "range";
    const k = e.key;
    if (k === "F9") {
      e.preventDefault();
      siguienteTema();
      return;
    }
    if (TECLAS[k]) {
      e.preventDefault();
      // F3 desde el PEQ: a la biblioteca.
      if (k === "F3" && vistaActual === "peq") return vista("lib");
      pulsar($(TECLAS[k]));
      return;
    }
    if (k === "Escape") {
      if (e.defaultPrevented) return;
      if (popAbierto()) {
        cerrarPops();
        return;
      }
      if (vistaActual === "peq") {
        // Escape dentro de un menú del PEQ solo cierra ese menú (lo hace él).
        if (e.target.closest && e.target.closest("#peq-autoeq-panel, #peq-presets, #peq-exportar-menu")) return;
        const menus = ["peq-presets", "peq-autoeq-panel"].filter((id) => !$(id).hidden);
        if (menus.length) menus.forEach((id) => ($(id).hidden = true));
        // Con la gráfica ampliada, Escape primero la devuelve a su sitio.
        else if (window.peqMaxi && window.peqMaxi(false)) return;
        else if (window.peqCerrar) window.peqCerrar();
        return;
      }
      // Con algo escrito en la búsqueda, Esc primero la vacía (esté o no el cursor en la barra).
      const fb = $("buscar");
      if (fb.value && (vistaActual === "lib" || e.target === fb)) {
        e.preventDefault();
        fb.value = "";
        fb.dispatchEvent(new Event("input", { bubbles: true }));
        fb.blur();
        devolverFoco();
        return;
      }
      if (vistaActual === "lib" && !enCampo && (filtroLib || formatoLib)) { formatoLib = formatoPrueba = null; window.ponerFiltroLib(null); }
      else if (vistaActual === "lib" && !enCampo) vista("ahora");
      // Dentro de un álbum, Esc vuelve a la lista de álbumes.
      else if (vistaActual === "ahora" && !enCampo) volverAlbumes();
      return;
    }
    if (enCampo || e.ctrlKey || e.metaKey || e.altKey) return;
    // Dentro del álbum, ←/→ avanzan o retroceden 5 s (con Mayús, 30 s).
    if ((k === "ArrowLeft" || k === "ArrowRight") && vistaActual === "ahora" && e.target.type !== "range") {
      e.preventDefault();
      saltar((k === "ArrowRight" ? 1 : -1) * (e.shiftKey ? SALTO_LARGO_S : SALTO_S));
      return;
    }
    if (e.code === TECLA_REPOSO && vistaActual === "ahora" && !e.repeat) {
      e.preventDefault();
      entrarReposo(true);
      return;
    }
    // En la biblioteca, Retroceso borra la última letra de la búsqueda aunque la barra no tenga el cursor
    // (y el eco del centro de la pantalla lo muestra igual que al escribir).
    if (k === "Backspace" && vistaActual === "lib" && $("buscar").value) {
      e.preventDefault();
      const f = $("buscar"), fin = f.value.length;
      f.focus();
      f.setRangeText("", fin - 1, fin, "end");
      f.dispatchEvent(new Event("input", { bubbles: true }));
      return;
    }
    if (k === "+") tamanoTexto(1);
    else if (k === "-") tamanoTexto(-1);
    // En la biblioteca (álbumes o pistas), cualquier carácter sin atajo se escribe directamente en el
    // filtro, sin tener que pulsarlo antes. Espacio (reproducir) y C (A/B) ya los ha cogido app.js.
    else if (vistaActual === "lib" && k.length === 1 && k !== " " && !e.defaultPrevented) {
      e.preventDefault();
      const f = $("buscar"), fin = f.value.length;
      f.focus();
      f.setRangeText(k, fin, fin, "end");
      f.dispatchEvent(new Event("input", { bubbles: true }));
    }
  });

  // ================================================================ eco de la búsqueda
  // Al escribir en el filtro de la biblioteca, lo escrito sale en grande en el centro de la pantalla, en ceniza:
  // la última letra entra con un pequeño salto y, tras un segundo sin teclear, el texto se disuelve.
  const eco = $("eco-busqueda"), ecoTx = eco.querySelector(".eco-tx"), ecoNueva = eco.querySelector(".eco-nueva");
  let ecoT = 0, ecoFinT = 0, ecoAntes = "";
  function disolverEco() {
    clearTimeout(ecoT);
    if (eco.hidden) return;
    eco.classList.add("disuelve");
    clearTimeout(ecoFinT);
    ecoFinT = setTimeout(() => { eco.hidden = true; eco.classList.remove("disuelve"); ecoAntes = ""; }, ECO.DISUELVE_MS);
  }
  $("buscar").addEventListener("input", () => {
    const v = $("buscar").value;
    if (vistaActual !== "lib" || !v.trim()) return disolverEco();
    clearTimeout(ecoFinT);
    eco.classList.remove("disuelve");
    eco.hidden = false;
    // si se añadió una letra al final, esa entra animada; si se borró o se cambió en medio, sin animar
    const anade = v.length > ecoAntes.length && v.startsWith(ecoAntes);
    ecoTx.textContent = anade ? v.slice(0, -1) : v;
    ecoNueva.textContent = anade ? v.slice(-1) : "";
    if (anade) { ecoNueva.classList.remove("entra"); void ecoNueva.offsetWidth; ecoNueva.classList.add("entra"); }
    eco.classList.toggle("largo", v.length > ECO.LARGO_DESDE);
    ecoAntes = v;
    clearTimeout(ecoT);
    ecoT = setTimeout(disolverEco, ECO.ESPERA_MS);
  });
  $("buscar").addEventListener("blur", () => { clearTimeout(ecoT); ecoT = setTimeout(disolverEco, ECO.AL_SALIR_MS); });

  // ================================================================ reposo
  // Si suena algo, estás en la vista del álbum y no tocas nada en 15 s, la interfaz se apaga
  // y queda solo el disco girando, con la barra de avance y el título debajo y la figura asomando por la esquina. Si la ventana está
  // en primer plano, además pasa a pantalla completa (y al despertar vuelve como estaba). Con V se abre al momento, aunque no suene nada.
  // Cualquier movimiento, clic o tecla lo despierta; ese primer clic o tecla no hace nada más.
  let reposoPusoCompleta = false;
  let reposoPedido = false;   // abierto con V: no se cierra porque la música se detenga
  let ultimoToque = performance.now(), reposo = 0, reposoT = 0, reposoXY = null; // reposo: 0 no, 1 apagando, 2 dentro
  const enReposo = () => reposo > 0;
  function rectArte() {
    const r = $("artbox").getBoundingClientRect();
    return { x: r.left, y: r.top, h: r.height };
  }
  // anima la caja del disco desde donde estaba (a) hasta donde queda ahora (FLIP)
  function viajeDisco(a, ms) {
    const ab = $("artbox"), b = rectArte();
    if (!b.h || !a.h) return;
    ab.getAnimations().forEach((x) => x.cancel());
    ab.animate([{ transformOrigin: "0 0", transform: `translate(${a.x - b.x}px, ${a.y - b.y}px) scale(${a.h / b.h})` }, { transformOrigin: "0 0", transform: "none" }],
      { duration: ms, easing: "cubic-bezier(.45,0,.2,1)" });
  }
  // la pantalla se abre desde su sitio hasta llenar la ventana
  function abrirPantalla(r0, ms, alReves) {
    const w = win.getBoundingClientRect();
    const ins = `inset(${r0.top - w.top}px ${w.right - r0.right}px ${w.bottom - r0.bottom}px ${r0.left - w.left}px)`;
    const k = [{ clipPath: ins }, { clipPath: "inset(0px 0px 0px 0px)" }];
    return sleeve.animate(alReves ? k.reverse() : k, { duration: ms, easing: "cubic-bezier(.5,0,.2,1)" });
  }
  win.style.setProperty("--reposo-viaje", REPOSO.VIAJE_MS + "ms");   // la barra y la figura aparecen cuando llega el disco
  let barraReposo = null;   // lienzos de la barra ampliada; null fuera del reposo
  function colocarReposo() {
    colocarFiguraReposo();
    medirBarraReposo();
  }
  // la escena del disco (ESCENA_PX) escalada al alto de la pantalla y movida para que la figura quede en la esquina
  function colocarFiguraReposo() {
    const F = REPOSO_FIGURA, ab = $("artbox"), caja = $("kaijuBox"), k = $("kaiju");
    const ks = parseFloat(getComputedStyle(caja).getPropertyValue("--ks")) || 1;
    const W = sleeve.clientWidth, H = sleeve.clientHeight, s = (Math.min(H, W / F.PROPORCION) * F.ESCENA_ALTO) / ESCENA_PX.alto;
    const der = (caja.offsetLeft + k.offsetWidth * ks) * s, abajo = (caja.offsetTop + k.offsetHeight * ks) * s;
    const x = Math.round(W * (1 - F.MARGEN_DER) - der - ab.offsetLeft), y = Math.round(H * (1 + F.ASOMA) - abajo - ab.offsetTop);
    $("artscale").style.transform = `translate(${x}px, ${y}px) scale(${s})`;
  }
  function medirBarraReposo() {
    const Q = REPOSO_BARRA, cv = $("cvReposo"), ab = $("artbox");
    const dpr = window.devicePixelRatio || 1, k = Math.max(1, Math.round(Q.ESCALA * dpr));
    const W = Math.floor((sleeve.clientWidth * Q.ANCHO * dpr) / k), H = Q.ALTO_PX;
    if (W <= 0) {
      barraReposo = null;
      return;
    }
    const nativa = document.createElement("canvas"), base = document.createElement("canvas");
    nativa.width = W;
    nativa.height = H;
    base.width = cv.width = W * k;
    base.height = cv.height = H * k;
    const ancho = cv.width / dpr, alPixel = (v) => Math.round(v * dpr) / dpr;
    cv.style.width = ancho + "px";
    cv.style.height = cv.height / dpr + "px";
    cv.style.left = alPixel((sleeve.clientWidth - ancho) / 2) + "px";
    cv.style.top = alPixel(ab.offsetTop + ab.offsetHeight + sleeve.clientHeight * Q.HUECO_DISCO) + "px";
    barraReposo = { nativa: { g: nativa.getContext("2d"), W, H }, base, gb: base.getContext("2d"), g: cv.getContext("2d"), k, letra: css("--font-ui"), tinta: css("--ink") };
  }
  // El título, centrado entre los corchetes: siempre en tinta con contorno negro, también sobre lo que ya sonó.
  function tituloReposo(g, { izq, der, y0, hb }) {
    const Q = REPOSO_BARRA, { k, letra, tinta } = barraReposo, titulo = visor.titulo.toUpperCase();
    if (!titulo) return;
    const fuente = (tam) => { g.font = `400 ${tam}px ${letra}`; };
    let tam = Math.round(hb * k * Q.LETRA);
    g.letterSpacing = Q.LETRA_ESPACIADO;
    fuente(tam);
    const cabe = (der - izq - 2 * Q.LETRA_MARGEN_PX) * k, mide = g.measureText(titulo).width;
    if (mide > cabe) fuente((tam = Math.floor((tam * cabe) / mide)));
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.lineJoin = "round";
    g.lineWidth = Q.CONTORNO_PX * k;
    const cx = ((izq + der) / 2) * k + tam * Q.LETRA_AJUSTE_X, cy = (y0 + hb / 2 + Q.LETRA_AJUSTE_Y_PX) * k;
    g.strokeStyle = RECORRIDO.HILO;
    g.strokeText(titulo, cx, cy);
    g.fillStyle = tinta;
    g.fillText(titulo, cx, cy);
  }
  function pintarBarraReposo(t) {
    const Q = REPOSO_BARRA, { nativa, base, gb, g, k } = barraReposo, DW = base.width, DH = base.height;
    const geo = pintarRecorrido(t, nativa);
    gb.clearRect(0, 0, DW, DH);
    gb.imageSmoothingEnabled = false;
    gb.drawImage(nativa.g.canvas, 0, 0, DW, DH);
    tituloReposo(gb, geo);
    g.clearRect(0, 0, DW, DH);
    g.drawImage(base, 0, 0);
    if (still) return;
    // el rodillo: las filas que cruza salen algo más vivas y un poco empujadas de lado
    const media = Q.RODILLO_MEDIA_PX * k, lado = Q.RODILLO_LADO_PX * k;
    const yr = (((t / MS_POR_SEGUNDO / Q.RODILLO_PERIODO_S) % Q.RODILLO_RECORRIDO) - Q.RODILLO_ANTES) * DH;
    for (let y = Math.max(0, Math.ceil(yr - media)); y < Math.min(DH, yr + media); y++) {
      const cerca = 1 - Math.abs(y - yr) / media, dx = Math.round(cerca * lado);
      g.clearRect(0, y, DW, 1);
      g.drawImage(base, 0, y, DW, 1, dx, y, DW, 1);
      g.globalCompositeOperation = "lighter";
      g.globalAlpha = Q.RODILLO_LUZ * cerca;
      g.drawImage(base, 0, y, DW, 1, dx, y, DW, 1);
      g.globalCompositeOperation = "source-over";
      g.globalAlpha = 1;
    }
  }
  function entrarReposo(pedido = false) {
    if (reposo) return;
    reposo = 1;
    reposoPedido = pedido;
    cerrarPops();
    window.cerrarMenuPista();
    if (document.hasFocus())
      invoke("pantalla_completa", { si: true }).then((hecho) => {
        if (!hecho) return;
        if (reposo) reposoPusoCompleta = true;
        else invoke("pantalla_completa", { si: false }).catch(() => {});   // ya despertó mientras tanto
      }).catch(() => {});
    win.classList.remove("reposo-vuelve");
    win.classList.add("reposo-va");
    reposoT = setTimeout(() => {
      reposo = 2;
      const a = rectArte(), r0 = sleeve.getBoundingClientRect();
      win.classList.add("reposo");
      colocarReposo();
      abrirPantalla(r0, REPOSO.ABRIR_MS);
      viajeDisco(a, REPOSO.VIAJE_MS);
    }, REPOSO.APAGAR_MS);
  }
  function salirReposo() {
    if (!reposo) return;
    clearTimeout(reposoT);
    if (reposoPusoCompleta) {
      reposoPusoCompleta = false;
      invoke("pantalla_completa", { si: false }).catch(() => {});
    }
    ultimoToque = performance.now();
    reposoXY = null;
    barraReposo = null;
    quietosPintados = false;   // la barra del transporte no se pintó mientras tanto
    if (reposo === 2) {
      const a = rectArte();
      win.classList.remove("reposo");
      viajeDisco(a, REPOSO.VUELTA_MS);
      requestAnimationFrame(fitArt);
    }
    reposo = 0;
    reposoPedido = false;
    win.classList.remove("reposo-va");
    win.classList.add("reposo-vuelve");
    setTimeout(() => { if (!reposo) win.classList.remove("reposo-vuelve"); }, REPOSO.VUELVE_MS);
  }
  const tocar = () => {
    ultimoToque = performance.now();
    quitarConsigna();
  };
  // dentro del reposo el primer clic o tecla solo despierta (no llega a la interfaz)
  const despertar = (e) => {
    if (!enReposo()) return tocar();
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.repeat) return;   // la tecla que lo abrió sigue pulsada
    if (e.type === "pointerdown") {
      tragarClic = true;
      setTimeout(() => { tragarClic = false; }, REPOSO.TRAGAR_CLIC_MS);
    }
    salirReposo();
  };
  let tragarClic = false;
  window.addEventListener("click", (e) => {
    if (!tragarClic) return;
    tragarClic = false;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);
  window.addEventListener("keydown", despertar, true);
  window.addEventListener("pointerdown", despertar, true);
  window.addEventListener("wheel", (e) => { if (enReposo()) salirReposo(); else tocar(); }, { capture: true, passive: true });
  window.addEventListener("pointermove", (e) => {
    if (!enReposo()) return tocar();
    // un temblor de un par de píxeles no cuenta; en coordenadas de la pantalla, que no cambian al pasar a pantalla completa
    if (!reposoXY) reposoXY = [e.screenX, e.screenY];
    else if (Math.abs(e.screenX - reposoXY[0]) + Math.abs(e.screenY - reposoXY[1]) > REPOSO.TEMBLOR_PX) salirReposo();
  }, true);
  // Solo con la ventana en primer plano: dejándola sonando detrás de otras (o en la bandeja) no entra, y si pierde
  // el foco más de un segundo, sale. Al volver a ella cuentan otra vez los 15 s.
  let sinFoco = 0;
  window.addEventListener("focus", tocar);
  window.addEventListener("resize", () => { if (reposo === 2) colocarReposo(); });
  setInterval(() => {
    const foco = document.hasFocus() && window.ventanaVisible();
    sinFoco = foco ? 0 : sinFoco + 1;
    const puede = vistaActual === "ahora" && (reposoPedido || estadoRepro !== "detenido") && !document.querySelector("dialog[open]") && sinFoco < REPOSO.SIN_FOCO_SONDEOS;
    if (enReposo()) {
      if (!puede) salirReposo();
    } else if (puede && foco && estadoRepro === "reproduciendo" && performance.now() - ultimoToque > REPOSO_MS) entrarReposo();
    tirarConsigna(ultimoToque);
  }, REPOSO.SONDEO_MS);

  // ================================================================ arranque

  document.body.dataset.theme = tema;
  $("nombre-tema").textContent = NOMBRE_TEMA[tema];
  if (prefs.fs >= TEXTO_PX.min && prefs.fs <= TEXTO_PX.max) win.style.setProperty("--fs", prefs.fs + "px");
  tamanoDisco(prefs.disco || DISCO_PCT.porDefecto, false);
  leerPaleta();
  pintarEncima();       // el relieve del centro no depende del color: una vez
  aplicarColor(false);  // (pinta el disco con el color que toque)
  fitArt();
  medirRecorrido();
  new ResizeObserver(medirRecorrido).observe($("cvSpine"));
  modo("albumes", true);
  pintarAhora();
  requestAnimationFrame(cuadro);
})();
