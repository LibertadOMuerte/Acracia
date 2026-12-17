# Curvas objetivo incluidas

Copias sin modificar de la carpeta `targets/` de AutoEq
(https://github.com/jaakkopasanen/AutoEq, commit 7ae0f56d53074872b028649617a22bbb4232feb7,
20-07-2025), con licencia MIT (ver `LICENSE-AutoEq.txt`).

| Archivo | Original en AutoEq | Equipo de medida |
|---|---|---|
| harman-over-ear-2018.csv | `targets/Harman over-ear 2018.csv` | GRAS 43AG / 45CA (IEC 60318-7) |
| diffuse-field-gras-kemar.csv | `targets/Diffuse field GRAS KEMAR.csv` | GRAS 43AG / KEMAR |
| diffuse-field-5128.csv | `targets/Diffuse field 5128.csv` | Brüel & Kjær 5128 |

## PEQdB Diamond β

`peqdb-diamond-beta.txt`: archivo «PEQdB Diamond β.txt» de PEQdB (https://peqdb.com),
sin modificar (dos columnas frecuencia / SPL absoluto, 384 puntos de 20 Hz a 20 kHz).
Licencia **CC BY**, según la indicó el usuario al aportarlo (2026-11-17): se acredita
a PEQdB en el programa (texto «Fuente» de la curva) y aquí. Equipo de medida: GRAS 43AG
(PEQdB basa sus curvas over-ear en medidas GRAS 43AG de Hangout.Audio).

## Mr. Coil Preferences

`mr-coil-preferences.csv`: la curva del usuario = PEQdB Diamond β + los 12 filtros activos
de su preset «Mr. Coil Preferences.txt» (2026-11-17; curva analógica de los filtros, sin
preamp; frente a los biquads del Cookbook a 48 kHz cambia como mucho 0.34 dB en 6 kHz).
Mismas 384 frecuencias que la Diamond β. Obra derivada de Diamond β (CC BY, crédito a PEQdB).
Se generó con la prueba `curva_base_con_filtros` de `src/audio/objetivos.rs`.

## Formato de las de AutoEq

Formato: `frequency,raw`, 695 frecuencias de 20 Hz a 19955 Hz, en dB.
Se compilan dentro del programa (`include_str!` en `src/audio/objetivos.rs`),
así que funcionan sin conexión.

No incluida (2026-11-17): la curva over-ear de Crinacle (no está publicada).
Se puede importar desde un archivo con «Importar curva objetivo…».
