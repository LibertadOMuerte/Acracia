# Dependencias modificadas

Copias de `symphonia-bundle-mp3` 0.5.5 y `symphonia-codec-vorbis` 0.5.5
(licencia MPL-2.0, https://github.com/pdeljanov/Symphonia), enlazadas desde
`Cargo.toml` con `[patch.crates-io]`.

Único cambio: los decodificadores originales recortan cada muestra a
[−1.0, 1.0] (`synthesis.rs` en MP3, `dsp.rs` en Vorbis). Aquí no se recorta:
los picos de un MP3 u Ogg por encima de 0 dBFS forman parte de la señal y el
reproductor los atenúa o los recorta solo en la salida (ESPECIFICACION.md §3.2).
Los dos cambios están marcados con `ReproductorHiFi:` en el código.

Al actualizar Symphonia, volver a copiar los dos crates de la versión nueva y
repetir el cambio (buscar `clamp(-1.0, 1.0)`).
