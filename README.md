# Acracia

**Reproductor de música para Windows pensado para la fidelidad:** salida *bit-perfect* directa al DAC (WASAPI exclusivo o ASIO), un ecualizador paramétrico (PEQ) propio más preciso que Equalizer APO, comparación A/B con el volumen igualado y, cuando no estás escuchando en el reproductor, la misma EQ aplicada a todo Windows.

Hecho en Rust (motor) y Tauri 2 (interfaz HTML/CSS/JS sin framework).

### [📥 Descargar](https://github.com/LibertadOMuerte/Acracia/releases/latest)

Instalador para Windows 10/11 (64 bits).


![Acracia reproduciendo](capturas/01-reproduciendo.png)

---

## Características

### Sonido sin tocar: *bit-perfect*

- **WASAPI exclusivo** (por eventos, prioridad MMCSS «Pro Audio», negociación exacta del formato) y **ASIO** con el driver del fabricante, sin el SDK de Steinberg.
- El reproductor se queda con el DAC: ni el mezclador de Windows ni sus efectos tocan la señal. Cada pista abre el DAC a su frecuencia y resolución.
- **Verificación demostrable**: CRC32 de lo que se entrega al driver frente al archivo, MD5 del FLAC, y loopback digital opcional. La ruta de señal dice si lo que suena es **Bit-perfect**, **Procesada**, **Lossy**, **Sistema** o **Sin DAC**, y por qué.
- **Gapless** real, también en AAC/ALAC dentro de M4A (retardo y relleno del codificador leídos de `elst` e `iTunSMPB`).
- **Volumen por hardware** del DAC cuando lo tiene (no toca las muestras). En modo exclusivo no hay volumen digital; en las salidas compartidas hay un atenuador digital aparte.
- **ReplayGain** aplicado con el volumen por hardware, para seguir siendo bit-perfect.
- Desconexión y reconexión del DAC en caliente: pausa, aviso, y vuelve donde estaba con el volumen restaurado.

![Salida](capturas/08-salida.png)

### Formatos

FLAC, ALAC, WAV (incluidos RF64/BW64, EXTENSIBLE y cabeceras rotas o truncadas), AIFF, APE, MP3, AAC, Ogg Vorbis y Opus.

- Sin pérdida: enteros alineados sin conversión.
- Con pérdida: decodificación en coma flotante **sin recorte** (se quitó el recorte interno de los decodificadores de MP3 y Vorbis). Si una pista pasa de 0 dBTP, se atenúa solo lo justo.

### Ecualizador paramétrico (PEQ)

![PEQ](capturas/03-peq.png)

- **Filtros *matched*** (idea de Martin Vicanek) en un SVF trapezoidal de 64 bits: la curva digital coincide con la analógica hasta Nyquist, sin el estrechamiento de los biquads del *Audio EQ Cookbook* en agudos. Campana, *shelf* de graves y de agudos; modo Cookbook opcional para que suene igual que en Poweramp.
- **Sobremuestreo automático**: si a la frecuencia de la pista el PEQ se aparta más de 0,01 dB de la curva ideal, trabaja a ×2 o ×4 y vuelve a bajar. El DAC no cambia de frecuencia.
- **Preamp automático exacto** por canción: mide el pico real (*true peak*, sobremuestreo ×4) después de la EQ sobre la pista entera y deja la salida en −1 dBTP. Sin limitador. Las pistas siguientes de la cola se miden por adelantado.
- **Una sola cuantización**: preamp, EQ, A/B y remuestreo van en `f64` y se pasa a entero una única vez, al final, con un solo dither TPDF (con conformado de ruido por debajo de 24 bits).
- **Bypass total**: con la EQ apagada o plana, el procesador no se ejecuta y la salida vuelve a ser bit-perfect.
- Cambios en vivo sin clics (rampas de 15 ms).
- EQ gráfica como FIR de fase mínima.

![Bandas del PEQ](capturas/06-peq-bandas.png)

### AutoEQ, perfiles y curvas objetivo

![AutoEQ](capturas/05-autoeq.png)

- **Buscador de AutoEQ** dentro de la app (≈8 850 auriculares). Descarga el perfil y lo guarda para usarlo sin conexión. También busca solo la medida en bruto de unos auriculares.
- **Importa** perfiles de Equalizer APO, Wavelet/AutoEq y Poweramp, y **exporta** a squig.link / Equalizer APO, Wavelet y Poweramp (ida y vuelta sin cambios).
- **Gráfica** con la respuesta de tus auriculares, la curva de la EQ, la curva objetivo y el espectro de lo que suena, con zoom e inspección punto a punto.
- **Curvas objetivo** incluidas: Harman over-ear 2018, Diffuse Field (GRAS y 5128) y otras; importa las tuyas o crea una desde tu medida y tu EQ.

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

### Renderer UPnP / OpenHome

- Acracia aparece en la red como reproductor UPnP AV y OpenHome: desde el teléfono, **BubbleUPnP**, **mConnect** o **Kazoo** pueden mandarle Qobuz o TIDAL (con tu cuenta) o tu servidor de música, y suena por la misma salida bit-perfect, con gapless y volumen por hardware.

### Biblioteca

![Biblioteca](capturas/02-biblioteca.png)

- Escaneo incremental con SQLite, portadas incrustadas o de carpeta, rejilla de álbumes y lista de pistas.
- Búsqueda que ignora acentos, filtros por artista y género, orden por artista o álbum, índice A–Z.
- Listas de reproducción, detección de duplicados, limpieza de nombres y **Revisar álbumes** con MusicBrainz.

### Ruta de señal

![Ruta de señal](capturas/04-ruta-senal.png)

Cada paso que atraviesa el audio (decodificación, preamp, sobremuestreo, PEQ, dither, volumen, DAC) con su formato y una explicación de qué le hace a la señal.

### Opciones

Todo en un árbol: biblioteca y carpetas, salida al DAC (frecuencia nativa o fija, fase del filtro, bits, conformado de ruido), volumen y ReplayGain, diagnóstico, ecualizador, interfaz y arranque. Cada opción explica qué hace.

![Opciones](capturas/09-opciones.png)

### Ventana y bandeja

- Inicio con Windows en la bandeja, «al cerrar, seguir en la bandeja» e instancia única (dos motores no se pelean por el DAC).
- Interfaz propia en español, con teclas de transporte, LCD, medidor L/R y espectro.
- Vista de reposo con el disco de lo que suena a pantalla completa.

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
| **Salida** | Una interfaz común con WASAPI exclusivo, WASAPI compartido, ASIO, ALSA (Linux), archivo y DAC simulado. Las salidas que piden datos desde su hilo leen de un búfer circular de tiempo real, sin asignar memoria ni bloquear. |
| **Hilo de tiempo real** | MMCSS «Pro Audio», memoria fijada, sin asignaciones; los *underruns* se cuentan y se muestran. |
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
