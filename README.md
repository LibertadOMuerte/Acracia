# Acracia

**Reproductor de música para Windows pensado para la fidelidad:** salida *bit-perfect* directa al DAC (WASAPI exclusivo o ASIO), DSD nativo por DoP, un ecualizador paramétrico (PEQ) propio más preciso que Equalizer APO, comparación A/B con el volumen igualado y, cuando no estás escuchando en el reproductor, la misma EQ aplicada a todo Windows.

Hecho en Rust (motor) y Tauri 2 (interfaz HTML/CSS/JS sin framework).

### [📥 Descargar](https://github.com/LibertadOMuerte/Acracia/releases/latest)

Instalador para Windows 10/11 (64 bits).


![Acracia reproduciendo](capturas/01-reproduciendo.png)

---

## Novedades de la 0.2.1

**Calidad y biblioteca**
- **Calidad real**: detecta archivos «falsos», como un FLAC que viene de un MP3/AAC, un CD subido a alta resolución o 16 bits rellenados hasta 24, con el espectro y lo que le falta marcado. Analiza toda la biblioteca en segundo plano o lo que elijas.
- **Clic derecho** en álbumes y canciones: ver en su carpeta, información del archivo (tamaño, fechas, etiquetas, volumen medido), buscar metadatos, analizar la calidad, añadir a una lista, quitar de la biblioteca (se recupera en Opciones) o eliminar del PC (a la Papelera, con confirmación).
- La biblioteca **se actualiza sola** cuando cambian las carpetas de música y **reconoce los archivos movidos o renombrados**, sin perder listas, historial ni análisis.
- La búsqueda separa **discos y canciones**.
- **Buscar metadatos** reintenta solo si MusicBrainz no responde.

**Ecualizador**
- **Perfiles**: «Crear perfil nuevo», vincular cada perfil a sus salidas desde el menú Perfil, guardar, importar y exportar.
- Un solo menú **Bandas**, control de **preamplificación** rediseñado y comparación **A/B** más clara.
- **Preamp automático por álbum**: todo el disco lleva el preamp de su pista más fuerte, así el volumen no salta entre pistas.
- **Uso del procesador** para el análisis de fondo, **límite de caché** en Opciones, menos consumo en reposo, y reordenar los filtros ya no obliga a medir otra vez.

**Interfaz**
- **Menús más legibles y coherentes**: el mismo estilo de encendido y apagado, de mayúsculas y de separadores en todos, y un árbol de Opciones más claro.
- **Ruta de señal** con atajos al ajuste de cada etapa, y la lista de **Salida** separada en WASAPI y ASIO.
- Visualizador del disco nuevo, y la tecla **V** lo abre desde un álbum.
- Arreglado el nombre del artista, que a veces no salía.

### También en la 0.2.0

DSD (DSF, DFF, ISO de SACD) nativo por DoP o ecualizado y remodulado; perfiles de EQ por salida, también en Equalizer APO; fin de los chasquidos al saltar, buscar o pausar; ventana del álbum y mapa de la biblioteca; **Buscar metadatos** con MusicBrainz y AcoustID; controles multimedia de Windows; la sesión se retoma al abrir; y se quitó el renderer UPnP.

## Características

### Sonido sin tocar: *bit-perfect*

- **WASAPI exclusivo** (por eventos, prioridad MMCSS «Pro Audio», negociación exacta del formato) y **ASIO** con el driver del fabricante, sin el SDK de Steinberg.
- El reproductor se queda con el DAC: ni el mezclador de Windows ni sus efectos tocan la señal. Cada pista abre el DAC a su frecuencia y resolución.
- **Verificación demostrable**: CRC32 de lo que se entrega al driver frente al archivo, MD5 del FLAC, y loopback digital opcional. La ruta de señal dice si lo que suena es **Bit-perfect**, **Procesada**, **Lossy**, **Sistema** o **Sin DAC**, y por qué.
- **Gapless** real, también en AAC/ALAC dentro de M4A (retardo y relleno del codificador leídos de `elst` e `iTunSMPB`).
- **Volumen por hardware** del DAC cuando lo tiene (no toca las muestras). En modo exclusivo no hay volumen digital; en las salidas compartidas hay un atenuador digital aparte.
- **ReplayGain** aplicado con el volumen por hardware, para seguir siendo bit-perfect.
- Desconexión y reconexión del DAC en caliente: pausa, aviso, y vuelve donde estaba con el volumen restaurado.
- **Sin chasquidos en los cortes**: al saltar, buscar, pausar o cerrar, la señal baja con un fundido de 5 ms en lugar de cortarse en seco, y el volumen del DAC (ReplayGain incluido) solo se mueve con el cable ya en silencio.

![Salida](capturas/08-salida.png)

### Calidad real

![Calidad real](capturas/12-calidad-real.png)

- Dice si un archivo sin pérdida es lo que dice ser o viene de un **MP3, AAC o Vorbis**, de un **CD subido a alta resolución** o de **16 bits rellenados hasta 24**.
- Junta pruebas independientes sobre varios tramos de la pista: dónde acaba el espectro y si es el muro seco de un códec, la huella de la transformada del códec y los bits que de verdad se usan.
- Cada informe se guarda en la biblioteca y no se repite mientras el archivo no cambie. «Biblioteca ▾ › Calidad real…» repasa todo en segundo plano y pone primero lo sospechoso; con el clic derecho, solo lo elegido.

### Formatos

FLAC, ALAC, WAV (incluidos RF64/BW64, EXTENSIBLE y cabeceras rotas o truncadas), AIFF, APE, WavPack, MP3, AAC, Ogg Vorbis, Opus y **DSD** (DSF, DFF e ISO de SACD).

- Sin pérdida: enteros alineados sin conversión.
- Con pérdida: decodificación en coma flotante **sin recorte** (se quitó el recorte interno de los decodificadores de MP3 y Vorbis). Si una pista pasa de 0 dBTP, se atenúa solo lo justo.

### DSD

- **DSF**, **DFF** (sin comprimir o con **DST**, decodificador propio a partir de la norma) e **imágenes ISO de SACD** (cada pista del área estéreo aparece en la biblioteca con su título).
- **DoP nativo**: el DSD llega intacto al DAC (DSD64 a DSD512, según lo que acepte), bit-perfect.
- **Con EQ**: el DSD pasa a PCM de 64 bits, se ecualiza con el PEQ y un modulador sigma-delta de 6.º orden lo vuelve a llevar a DSD de la misma frecuencia. Encender o apagar la EQ no cambia el volumen.
- Para DAC sin DoP, conversión a PCM de 176,4/192 kHz con filtros de 150 dB de rechazo.

### Ecualizador paramétrico (PEQ)

![PEQ](capturas/03-peq.png)

- **Filtros *matched*** (idea de Martin Vicanek) en un SVF trapezoidal de 64 bits: la curva digital coincide con la analógica hasta Nyquist, sin el estrechamiento de los biquads del *Audio EQ Cookbook* en agudos. Campana, *shelf* de graves y de agudos; modo Cookbook opcional para que suene igual que en Poweramp.
- **Sobremuestreo automático**: si a la frecuencia de la pista el PEQ se aparta más de 0,01 dB de la curva ideal, trabaja a ×2 o ×4 y vuelve a bajar. El DAC no cambia de frecuencia.
- **Preamp automático exacto** por canción o por álbum (todo el disco con el de su pista más fuerte, como el `ALBUM_PEAK` de ReplayGain): mide el pico real (*true peak*, sobremuestreo ×4) después de la EQ sobre la pista entera y deja la salida en −1 dBTP. Sin limitador. Las pistas siguientes de la cola se miden por adelantado.
- **Una sola cuantización**: preamp, EQ, A/B y remuestreo van en `f64` y se pasa a entero una única vez, al final, con un solo dither TPDF (con conformado de ruido por debajo de 24 bits).
- La medida corre en segundo plano con el **uso del procesador** que elijas (por defecto, un solo hilo y como mucho la cuarta parte del procesador), y la caché de picos y portadas tiene un **límite** en Opciones.
- **Bypass total**: con la EQ apagada o plana, el procesador no se ejecuta y la salida vuelve a ser bit-perfect.
- Cambios en vivo sin clics (rampas de 15 ms).
- EQ gráfica como FIR de fase mínima.

### AutoEQ, perfiles y curvas objetivo

![AutoEQ](capturas/05-autoeq.png)

- **Buscador de AutoEQ** dentro de la app (≈8 850 auriculares). Descarga el perfil y lo guarda para usarlo sin conexión. También busca solo la medida en bruto de unos auriculares.
- **Importa** perfiles de Equalizer APO, Wavelet/AutoEq y Poweramp, y **exporta** a squig.link / Equalizer APO, Wavelet y Poweramp (ida y vuelta sin cambios).
- **Perfiles**: «Crear perfil nuevo», guardar, importar y exportar, desde el menú Perfil. Ahí mismo se vincula cada perfil a sus salidas.
- **Perfiles por salida**: cada salida (DAC, monitor, altavoces…) tiene su propio perfil, que se carga solo al elegirla. WASAPI exclusivo, compartido y el ASIO del mismo DAC comparten perfil, y en Equalizer APO cada salida de Windows lleva su propia EQ.
- **Gráfica** con la respuesta de tus auriculares, la curva de la EQ, la curva objetivo y el espectro de lo que suena, con zoom e inspección punto a punto.
- **Curvas objetivo** incluidas: Harman over-ear 2018, Diffuse Field (GRAS y 5128) y otras; importa las tuyas o crea una desde tu medida y tu EQ.

![Perfiles](capturas/06-perfiles.png)

### Comparación A/B con el volumen igualado

- Alterna entre **A** (tu EQ) y **B** (sin EQ, otro preset, otro perfil importado o de AutoEQ) al **mismo volumen percibido**, medido con **EBU R128 / ITU-R BS.1770-4** sobre la pista entera. Así ninguno suena «mejor» solo por estar más fuerte.
- Cambio instantáneo sin clics (fundido de 40 ms, los filtros nunca se paran) y **⇄ Intercambiar** para quedarte con B.
- Tecla **C** desde cualquier pantalla.

### Modo sistema con Equalizer APO

> **El modo SISTEMA requiere [Equalizer APO](https://sourceforge.net/projects/equalizerapo/) instalado** en la salida que uses (con su *Device Selector*). Sin él, Acracia funciona igual en modo exclusivo, pero no puede ecualizar el resto de Windows.

- Un interruptor **EXCLUSIVO / SISTEMA**: en SISTEMA el reproductor suelta el DAC y la **misma EQ** se aplica a todo el audio de Windows a través de Equalizer APO.
- Acracia no usa los biquads de APO: le entrega la respuesta al impulso exacta de su propio PEQ como **FIR de fase mínima** (WAV float32 para cada frecuencia de muestreo, con `Include` en `config.txt`). Diferencia con el PEQ del reproductor: ≤ 0,004 dB.
- Tus propias líneas de `config.txt` se respetan y se restauran; «Quitar de APO» lo deja todo como estaba.
- **EQ siempre en Windows** (activada por defecto; se puede apagar en Opciones): la EQ sigue activa en APO también en modo exclusivo, para que el resto de Windows nunca suene sin ella.

![Equalizer APO](capturas/10-equalizer-apo.png)

### Biblioteca

![Biblioteca](capturas/02-biblioteca.png)

- Escaneo incremental con SQLite, portadas incrustadas o de carpeta, rejilla de álbumes y lista de pistas. Las miniaturas se guardan en disco: la rejilla abre al momento sin volver a leer las portadas.
- **Ventana del álbum**: al abrir un disco, un marco crece desde su portada y el álbum se dibuja línea a línea, con su etiqueta de vinilo y «Otros discos» del artista.
- **Mapa de la biblioteca** en la barra de arriba: una celda por disco en el color de su portada, que muestra qué pasa el filtro y salta a ese disco con un clic.
- Búsqueda que ignora acentos, filtros por artista y género, orden por artista o álbum, índice A–Z.
- **Se actualiza sola**: Windows avisa de lo que cambia en las carpetas de música y se mira solo eso. Un disco desconectado conserva sus pistas hasta que vuelve.
- **Archivos movidos o renombrados**: se reconocen por cómo suenan (formato y duración exactos) y su título, y listas, historial e informes pasan a la ruta nueva.
- **Clic derecho** en un álbum o canción: ver en carpeta, información del archivo, buscar metadatos, analizar calidad, listas, quitar de la biblioteca o eliminar del PC (siempre a la Papelera, con confirmación).
- Búsqueda que separa discos y canciones.
- Listas de reproducción, historial, detección de duplicados, limpieza de nombres y **Revisar álbumes** con MusicBrainz.
- **Buscar metadatos**: para lo que llega sin etiquetas o con las de un vídeo («Artista - Canción (Official Video)»), busca el álbum entero o cada canción en MusicBrainz, por texto o por su **huella acústica** (AcoustID). Los cambios salen como un diff con casillas, nada se escribe hasta pulsar Escribir, y se puede deshacer. Si MusicBrainz no responde, reintenta solo.

![Ventana del álbum](capturas/11-album.png)

![Clic derecho en una canción](capturas/13-clic-derecho.png)

### Ruta de señal

![Ruta de señal](capturas/04-ruta-senal.png)

Cada paso que atraviesa el audio (decodificación, preamp, sobremuestreo, PEQ, dither, volumen, DAC) con su formato y una explicación de qué le hace a la señal. Cada etapa que depende de un ajuste lleva un atajo que lo abre en Opciones.

### Opciones

Todo en un árbol: biblioteca y carpetas, salida al DAC (frecuencia nativa o fija, fase del filtro, bits, conformado de ruido), volumen y ReplayGain, diagnóstico, ecualizador, interfaz y arranque. Cada opción explica qué hace.

![Opciones](capturas/09-opciones.png)

### Ventana y bandeja

- **Controles multimedia de Windows**: las teclas multimedia del teclado y de los auriculares, y el panel de Windows (volumen, pantalla de bloqueo) con título, artista y carátula, también con la ventana oculta en la bandeja.
- Al abrir, retoma la cola y el punto donde ibas.
- Inicio con Windows en la bandeja, «al cerrar, seguir en la bandeja» e instancia única (dos motores no se pelean por el DAC).
- Interfaz propia en español, con menús coherentes y fáciles de leer (el mismo encendido y apagado, mayúsculas y separadores en todos), teclas de transporte, medidor L/R y espectro.
- Vista de reposo con el disco de lo que suena a pantalla completa; la tecla **V** la abre desde un álbum.

![Reposo](capturas/07-reposo.png)

---

## Cómo funciona por dentro

```
archivo ─► decodificador (Symphonia) ─► f64 ─► preamp auto ─► [subida] ─► PEQ matched ─► [bajada] ─► dither TPDF ─► entero 24/32 bits ─► WASAPI exclusivo / ASIO ─► DAC
                                                             └────────────── una sola cadena ───────────────┘
            sin EQ: los enteros del archivo pasan intactos ───────────────────────────────────────────────────► DAC
```

| Pieza | Qué hace |
|---|---|
| **Motor** | Hilo propio con cola, transporte, gapless con la salida abierta y reapertura solo cuando cambia el formato. Nunca llama a la interfaz: se comunica por canales y un estado compartido. |
| **Salida** | Una interfaz común con WASAPI exclusivo, WASAPI compartido, ASIO, ALSA (Linux), archivo y DAC simulado. Las salidas que piden datos desde su hilo leen de un búfer circular de tiempo real, sin asignar memoria ni bloquear. El lado de tiempo real cuida la continuidad de la señal en cada corte. |
| **Hilo de tiempo real** | MMCSS «Pro Audio», memoria fijada, sin asignaciones; los *underruns* se cuentan y se muestran. |
| **DSD** | DSF/DFF/ISO de SACD y DST propios; DoP directo, o a PCM de 64 bits y de vuelta a DSD con un modulador sigma-delta cuando hay EQ. |
| **Remuestreo** | Solo si el DAC no acepta la frecuencia de la pista: sinc de 64 bits (≈180 dB de rechazo), fase mínima, intermedia o lineal, sin recortes. |
| **Analizador** | Mide pico real y sonoridad (EBU R128) en paralelo por trozos, por la misma cadena que suena, con caché por pista y por EQ. |
| **Modo sistema** | Detecta Equalizer APO en el registro, genera los FIR y escribe su configuración de forma atómica (APO recarga solo). |
| **Interfaz** | Tauri 2 + WebView2; HTML/CSS/JS sin framework. |

### Verificado en pruebas de banco

- FLAC 16/44.1, FLAC 24/96 y WAV: **0 muestras distintas** frente a ffmpeg (1,1 millones de muestras).
- WAV de 8 a 32 bits, flotante, multicanal, RF64 y cabeceras rotas: 25 de 25 casos idénticos.
- MP3 frente a ffmpeg: error RMS −128 dB, sin recorte.
- Motor con gapless y reapertura a 96 kHz: salida **idéntica byte a byte** a la fuente.
- Una sola cuantización: error frente a la cadena ideal de 0,25 LSB² (exactamente un dither TPDF).
- PEQ con sobremuestreo ×2: 0,002 dB de la curva analógica (0,09 dB sin él).
- A/B: 0,00 LU de diferencia entre los dos lados con perfiles reales.
- Saltos rápidos entre pistas de 44,1 y 48 kHz, búsquedas y pausas: el cable del DAC (grabado entero) nunca salta más que la propia señal.
- En uso diario con DAC USB reales.

---

## Requisitos

- Windows 10 u 11 (64 bits). WebView2 ya viene con el sistema.
- Un DAC con WASAPI exclusivo o driver ASIO (también funciona con la salida normal de Windows).
- **Equalizer APO**, solo para el modo SISTEMA.

## Instalar

Descarga `Acracia_…_x64-setup.exe` de la [última versión](https://github.com/LibertadOMuerte/Acracia/releases/latest) y ábrelo. Se instala para tu usuario, sin permisos de administrador.

## Compilar

Requisitos (una sola vez):

1. Rust con `rustup` y la toolchain `x86_64-pc-windows-msvc` (la predeterminada en Windows).
2. Visual Studio Build Tools con la carga de trabajo **«Desarrollo para el escritorio con C++»**.
3. WebView2 (ya viene con Windows 10/11).

```powershell
cd src-tauri
cargo run --release                      # la primera vez tarda varios minutos
.\target\release\reproductor_hifi.exe     # ejecutar sin recompilar
```

ASIO no necesita nada más para compilar (ni el SDK de Steinberg ni LLVM): basta con el driver ASIO del DAC.

## Licencia

Acracia se distribuye bajo la **[Licencia de Software Anticapitalista (ACSL) v1.4](LICENSE)**. Puedes usarlo, copiarlo, modificarlo y distribuirlo si eres una persona que trabaja para sí misma, una organización sin ánimo de lucro, una institución educativa o una organización que reparte las ganancias entre todos sus miembros (donde todos los dueños trabajan y todos los trabajadores son dueños), y no eres policía ni ejército ni trabajas para ellos. Lee el texto completo en [LICENSE](LICENSE).

La ACSL cubre solo el código propio de Acracia. Las bibliotecas, fuentes y curvas objetivo de terceros conservan su licencia: ver [AVISOS.md](AVISOS.md) y [LICENCIAS-TERCEROS.md](LICENCIAS-TERCEROS.md).
