# Curvas objetivo incluidas

Se compilan dentro del programa (`include_str!` en `src/audio/objetivos.rs`), así que funcionan sin conexión.

## AutoEq (MIT)

Copias sin modificar de la carpeta `targets/` de AutoEq
(https://github.com/jaakkopasanen/AutoEq, commit 7ae0f56d53074872b028649617a22bbb4232feb7),
con licencia MIT (ver `LICENSE-AutoEq.txt`).

| Archivo | Original en AutoEq | Equipo de medida |
|---|---|---|
| harman-over-ear-2018.csv | `targets/Harman over-ear 2018.csv` | GRAS 43AG / 45CA (IEC 60318-7) |
| diffuse-field-gras-kemar.csv | `targets/Diffuse field GRAS KEMAR.csv` | GRAS 43AG / KEMAR |
| diffuse-field-5128.csv | `targets/Diffuse field 5128.csv` | Brüel & Kjær 5128 |

Formato: `frequency,raw`, 695 frecuencias de 20 Hz a 19955 Hz, en dB.

## PEQdB Diamond β (CC BY 4.0)

`peqdb-diamond-beta.txt`: archivo «PEQdB Diamond β.txt» de PEQdB (https://peqdb.com), sin modificar
(dos columnas frecuencia / SPL absoluto, 384 puntos de 20 Hz a 20 kHz). Licencia Creative Commons
Atribución 4.0 Internacional (https://creativecommons.org/licenses/by/4.0/). Equipo de medida: GRAS 43AG.

## Mr. Coil Preferences (CC BY 4.0)

`mr-coil-preferences.csv`: PEQdB Diamond β con 12 filtros paramétricos sumados (su curva analógica,
sin preamp), en las mismas 384 frecuencias. Obra derivada de Diamond β: se distribuye bajo
CC BY 4.0, con crédito a PEQdB. Se genera con la prueba `curva_base_con_filtros` de `src/audio/objetivos.rs`.
