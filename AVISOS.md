# Avisos de terceros

El código de Acracia se distribuye bajo la **ACSL v1.4** (ver `LICENSE`). Esa licencia cubre solo el código propio de Acracia. Lo que se enumera aquí es de terceros, se incluye con permiso de sus licencias y **conserva su propia licencia**: la ACSL no se aplica a estos archivos ni restringe lo que sus licencias permiten.

Las bibliotecas de Rust con las que se compila el programa y sus licencias están en `LICENCIAS-TERCEROS.md`.

## Decodificadores de Symphonia modificados (MPL-2.0)

`src-tauri/vendor/symphonia-bundle-mp3/` y `src-tauri/vendor/symphonia-codec-vorbis/` son copias de Symphonia 0.5.5 (© The Project Symphonia Developers, https://github.com/pdeljanov/Symphonia) con un cambio: no recortan las muestras a ±1,0. Los cambios están marcados en el código con `ReproductorHiFi:`. Estos archivos siguen bajo la **Mozilla Public License 2.0** (https://mozilla.org/MPL/2.0/), y su código fuente es el de esas carpetas.

## Fuentes tipográficas (`ui/fuentes/`)

| Fuente | Autor | Licencia |
|---|---|---|
| IBM Plex Mono | IBM Corp. | SIL Open Font License 1.1 (`IBMPlexMono-LICENSE.txt`) |
| Roboto Mono | The Roboto Mono Project Authors | Apache License 2.0 (`RobotoMono-LICENSE.txt`) |
| Silkscreen | Jason Kottke | SIL Open Font License 1.1 (`Silkscreen-LICENSE.txt`) |
| Tabler Icons | Paweł Kuna | MIT (`TablerIcons-LICENSE.txt`) |
| Unscii 16 | Viznut | Dominio público, CC0 1.0 (`Unscii16-LICENSE.txt`) |

Las fuentes con licencia OFL se pueden incluir en el programa, pero no venderse por separado.

## Curvas objetivo (`src-tauri/objetivos/`)

- `harman-over-ear-2018.csv`, `diffuse-field-gras-kemar.csv`, `diffuse-field-5128.csv`: de AutoEq (© Jaakko Pasanen, https://github.com/jaakkopasanen/AutoEq), licencia **MIT** (`LICENSE-AutoEq.txt`).
- `peqdb-diamond-beta.txt`: «PEQdB Diamond β», de PEQdB (https://peqdb.com), licencia **Creative Commons Atribución 4.0 Internacional (CC BY 4.0)**, https://creativecommons.org/licenses/by/4.0/. Sin modificar.
- `mr-coil-preferences.csv`: obra derivada de PEQdB Diamond β (crédito a PEQdB, CC BY 4.0) con los filtros de Mr. Coil sumados. Cambio: se le sumó la curva de esos filtros. Este archivo también se distribuye bajo CC BY 4.0, no bajo la ACSL.

Los perfiles y medidas que el buscador de AutoEQ descarga mientras usas el programa no están en este repositorio: se bajan de AutoEq en tu equipo.

## Arte ASCII

- Kaiju ASCII de la vista de reposo (`ui/consola.js`): **Ooyamaneko**.

## Servicios y programas externos

- **Equalizer APO** (© Jonas Thedering, GPL-2.0, https://sourceforge.net/projects/equalizerapo/) no se incluye. Acracia solo escribe archivos en su carpeta de configuración y, si lo pides, descarga el instalador oficial de SourceForge, que muestra su propia licencia.
- **ASIO** es una marca y tecnología de Steinberg Media Technologies GmbH. Acracia no incluye el SDK de ASIO: habla con los drivers instalados a través de su interfaz COM.
- **MusicBrainz** (https://musicbrainz.org): «Revisar álbumes» y «Buscar metadatos» consultan su servicio web; sus datos principales son de dominio público (CC0). Las carátulas vienen del Cover Art Archive.
- **AcoustID** (https://acoustid.org): «Buscar metadatos» le manda la huella acústica de una canción (calculada en tu equipo con `rusty-chromaprint`) para reconocerla.
