//! Gapless en MP4/M4A (§3.3): retardo y relleno del codificador.
//!
//! Un codificador AAC añade al principio unos frames de «cebado» (1024 en
//! `ffmpeg` y fdk, 2112 en los de Apple) y rellena el último paquete hasta
//! completarlo. El contenedor dice cuánto sobra de dos maneras:
//!
//! - **Lista de ediciones** (`moov/trak/edts/elst`): la primera edición no
//!   vacía empieza en `media_time` (el retardo, en la escala de la pista,
//!   `mdhd`) y dura `segment_duration` (en la escala de la película, `mvhd`).
//!   `ffmpeg` usa una escala de película de 1000: la duración va en
//!   milisegundos y el final solo se sabe a ±½ ms. Pero `ffmpeg` también
//!   deja en la tabla de muestras la duración exacta del último paquete
//!   (`mdhd` = retardo + frames originales): si cae dentro de ese ±½ ms,
//!   manda la de la tabla.
//! - **`iTunSMPB`** (`moov/udta/meta/ilst/----`, de iTunes): retardo, relleno
//!   y número exacto de frames originales, en hexadecimal.
//!
//! Symphonia 0.5 lee `elst` pero no lo aplica, y no lee `iTunSMPB`; el
//! decodificador (`decodificador.rs`) recorta con lo que devuelve este
//! módulo. Retardo: el de `elst` (como `ffmpeg`); si no hay, el de
//! `iTunSMPB`. Frames válidos: los de `iTunSMPB` (exactos); si no hay, los de
//! `elst`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Mayor `moov` que se lee (las tablas de una pista de horas ocupan pocos MB).
const MOOV_MAXIMO: u64 = 64 << 20;
/// Cabecera de una caja: tamaño (4 bytes) y tipo (4); con tamaño de 64
/// bits, 8 bytes más.
const TAM_CAJA: usize = 4;
const CABECERA_CAJA: usize = 8;
const ID_CAJA: usize = CABECERA_CAJA - TAM_CAJA;
const CABECERA_EXTENDIDA: usize = 16;
/// Tamaños especiales: 1 = el de verdad va en 64 bits; 0 = hasta el final.
const TAM_ES_EXTENDIDO: u64 = 1;
const TAM_HASTA_EL_FINAL: u64 = 0;
/// Versión y banderas delante del cuerpo de una caja completa.
const VERSION_Y_BANDERAS: usize = 4;
/// Versión de las cajas con campos de 64 bits.
const VERSION_64: u8 = 1;
/// `mvhd`/`mdhd`: escala y duración tras las fechas de creación y
/// modificación (de 32 o de 64 bits).
const ESCALA_V0: usize = VERSION_Y_BANDERAS + 8;
const ESCALA_V1: usize = VERSION_Y_BANDERAS + 16;
const DURACION_V0: usize = VERSION_Y_BANDERAS + 12;
const DURACION_V1: usize = VERSION_Y_BANDERAS + 20;
/// `elst`: número de entradas, primera entrada, largo de cada una y cuántas
/// se miran como mucho.
const ELST_CUENTA: usize = VERSION_Y_BANDERAS;
const ELST_ENTRADAS: usize = ELST_CUENTA + size_of::<u32>();
const ELST_ENTRADA_V0: usize = 12;
const ELST_ENTRADA_V1: usize = 20;
const ELST_MAX: usize = 64;
/// `hdlr`: tipo de pista tras versión, banderas y un campo reservado.
const HDLR_TIPO: usize = 8;
/// `data`: tipo (4) e idioma (4) delante del texto.
const DATA_CABECERA: usize = 8;
/// Campos de `iTunSMPB` (en hexadecimal): retardo, relleno y frames.
const BASE_HEX: u32 = 16;
const ITUNSMPB_RETARDO: usize = 1;
const ITUNSMPB_RELLENO: usize = 2;
const ITUNSMPB_FRAMES: usize = 3;

/// Recorte gapless de una pista, en frames a su frecuencia de muestreo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorte {
    /// Frames del principio que no son audio (cebado del codificador).
    pub retardo: u64,
    /// Frames de audio de verdad después del retardo, si se sabe.
    pub validos: Option<u64>,
    /// De dónde sale: «elst», «iTunSMPB» o «elst+iTunSMPB».
    pub fuente: &'static str,
}

/// Lee el recorte gapless de un MP4/M4A. `None` si no es MP4, no hay pista de
/// audio o no trae ni lista de ediciones ni `iTunSMPB` útiles.
pub fn leer(ruta: &Path, frecuencia: u32) -> Option<Recorte> {
    let mut f = File::open(ruta).ok()?;
    let moov = buscar_moov(&mut f)?;
    analizar_moov(&moov, frecuencia)
}

/// Busca la caja `moov` en el nivel superior del archivo y la lee entera.
fn buscar_moov(f: &mut File) -> Option<Vec<u8>> {
    let largo = f.metadata().ok()?.len();
    let mut pos = 0u64;
    let mut primera = true;
    while largo.saturating_sub(pos) >= CABECERA_CAJA as u64 {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut cab = [0u8; CABECERA_EXTENDIDA];
        f.read_exact(&mut cab[..CABECERA_CAJA]).ok()?;
        let mut tam = u32::from_be_bytes(cab[..TAM_CAJA].try_into().ok()?) as u64;
        let tipo: [u8; ID_CAJA] = cab[TAM_CAJA..CABECERA_CAJA].try_into().ok()?;
        // Un MP4 empieza por `ftyp` (o, en algunos QuickTime, por otras
        // cajas conocidas). Si no, no es un MP4 y no se sigue leyendo.
        if primera && !matches!(&tipo, b"ftyp" | b"moov" | b"free" | b"skip" | b"wide" | b"mdat") {
            return None;
        }
        primera = false;
        let mut cabecera = CABECERA_CAJA as u64;
        if tam == TAM_ES_EXTENDIDO {
            f.read_exact(&mut cab[CABECERA_CAJA..CABECERA_EXTENDIDA]).ok()?;
            tam = u64::from_be_bytes(cab[CABECERA_CAJA..CABECERA_EXTENDIDA].try_into().ok()?);
            cabecera = CABECERA_EXTENDIDA as u64;
        } else if tam == TAM_HASTA_EL_FINAL {
            tam = largo - pos;
        }
        if tam < cabecera {
            return None;
        }
        if &tipo == b"moov" {
            let cuerpo = (tam - cabecera).min(largo - pos - cabecera);
            if cuerpo > MOOV_MAXIMO {
                return None;
            }
            let mut v = vec![0u8; cuerpo as usize];
            f.read_exact(&mut v).ok()?;
            return Some(v);
        }
        pos = pos.checked_add(tam)?;
    }
    None
}

/// Cajas hijas de un bloque: (tipo, cuerpo).
fn cajas(mut b: &[u8]) -> Vec<([u8; ID_CAJA], &[u8])> {
    let mut v = Vec::new();
    while b.len() >= CABECERA_CAJA {
        let mut tam = u32::from_be_bytes(b[..TAM_CAJA].try_into().unwrap()) as usize;
        let tipo = b[TAM_CAJA..CABECERA_CAJA].try_into().unwrap();
        let mut cab = CABECERA_CAJA;
        if tam as u64 == TAM_ES_EXTENDIDO {
            if b.len() < CABECERA_EXTENDIDA {
                break;
            }
            tam = u64::from_be_bytes(b[CABECERA_CAJA..CABECERA_EXTENDIDA].try_into().unwrap()).min(usize::MAX as u64) as usize;
            cab = CABECERA_EXTENDIDA;
        } else if tam as u64 == TAM_HASTA_EL_FINAL {
            tam = b.len();
        }
        if tam < cab || tam > b.len() {
            break;
        }
        v.push((tipo, &b[cab..tam]));
        b = &b[tam..];
    }
    v
}

fn hija<'a>(b: &'a [u8], tipo: &[u8; ID_CAJA]) -> Option<&'a [u8]> {
    cajas(b).into_iter().find(|(t, _)| t == tipo).map(|(_, c)| c)
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + size_of::<u32>())?.try_into().ok()?))
}

fn be64(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + size_of::<u64>())?.try_into().ok()?))
}

/// Escala de tiempo de `mvhd` o `mdhd` (misma disposición en las dos).
fn escala(caja: &[u8]) -> Option<u32> {
    let version = *caja.first()?;
    let ts = if version == VERSION_64 { be32(caja, ESCALA_V1)? } else { be32(caja, ESCALA_V0)? };
    (ts > 0).then_some(ts)
}

/// Duración de `mvhd` o `mdhd`, en su escala.
fn duracion(caja: &[u8]) -> Option<u64> {
    let version = *caja.first()?;
    if version == VERSION_64 {
        be64(caja, DURACION_V1)
    } else {
        be32(caja, DURACION_V0).map(u64::from).filter(|&d| d != u32::MAX as u64)
    }
}

/// Primera edición no vacía de `elst`: (duración en escala de película,
/// inicio en escala de la pista).
fn primera_edicion(elst: &[u8]) -> Option<(u64, i64)> {
    let version = *elst.first()?;
    let n = be32(elst, ELST_CUENTA)? as usize;
    let paso = if version == VERSION_64 { ELST_ENTRADA_V1 } else { ELST_ENTRADA_V0 };
    for k in 0..n.min(ELST_MAX) {
        let i = ELST_ENTRADAS + k * paso;
        let (dur, inicio) = if version == VERSION_64 {
            (be64(elst, i)?, be64(elst, i + size_of::<u64>())? as i64)
        } else {
            (be32(elst, i)? as u64, be32(elst, i + size_of::<u32>())? as i32 as i64)
        };
        // −1: edición vacía (silencio para sincronizar con vídeo).
        if inicio >= 0 {
            return Some((dur, inicio));
        }
    }
    None
}

/// `meta` es una caja completa (versión y banderas) en MP4 pero no en
/// algunos QuickTime: se distingue mirando si empieza por una caja.
fn cuerpo_meta(meta: &[u8]) -> &[u8] {
    match meta.get(VERSION_Y_BANDERAS..VERSION_Y_BANDERAS + ID_CAJA) {
        Some(t) if t == b"hdlr" || t == b"ilst" || t == b"keys" => meta,
        _ => meta.get(VERSION_Y_BANDERAS..).unwrap_or(&[]),
    }
}

/// Texto de `iTunSMPB` dentro de `udta` (de `moov` o de la pista).
fn itunsmpb(udta: &[u8]) -> Option<String> {
    let meta = cuerpo_meta(hija(udta, b"meta")?);
    let ilst = hija(meta, b"ilst")?;
    for (t, c) in cajas(ilst) {
        if &t != b"----" {
            continue;
        }
        let mut nombre = None;
        let mut dato = None;
        for (t2, c2) in cajas(c) {
            match &t2 {
                // `name` y `mean` llevan versión y banderas delante.
                b"name" => nombre = c2.get(VERSION_Y_BANDERAS..).map(|n| String::from_utf8_lossy(n).into_owned()),
                b"data" => dato = c2.get(DATA_CABECERA..).map(|d| String::from_utf8_lossy(d).into_owned()),
                _ => {}
            }
        }
        if nombre.as_deref() == Some("iTunSMPB") {
            return dato;
        }
    }
    None
}

/// `" 00000000 00000840 000001CC 0000000000A1B2C3 …"` → (retardo, relleno,
/// frames originales).
fn leer_itunsmpb(texto: &str) -> Option<(u64, u64, u64)> {
    let campos: Vec<u64> = texto
        .split_whitespace()
        .map(|c| u64::from_str_radix(c.trim_matches('\0'), BASE_HEX))
        .collect::<Result<_, _>>()
        .ok()?;
    if campos.len() <= ITUNSMPB_FRAMES {
        return None;
    }
    Some((campos[ITUNSMPB_RETARDO], campos[ITUNSMPB_RELLENO], campos[ITUNSMPB_FRAMES]))
}

/// Pasa `v` de la escala `de` a frames a `fs`, redondeando.
fn a_frames(v: u64, de: u32, fs: u32) -> u64 {
    if de == fs {
        return v;
    }
    ((v as u128 * fs as u128 + de as u128 / 2) / de as u128) as u64
}

/// Recorte a partir del contenido de `moov` (pública para las pruebas).
pub fn analizar_moov(moov: &[u8], frecuencia: u32) -> Option<Recorte> {
    let escala_pelicula = hija(moov, b"mvhd").and_then(escala);
    // Primera pista de sonido (la que elige el decodificador).
    let mut pista = None;
    for (t, trak) in cajas(moov) {
        if &t != b"trak" {
            continue;
        }
        let Some(mdia) = hija(trak, b"mdia") else { continue };
        let es_sonido = hija(mdia, b"hdlr").and_then(|h| h.get(HDLR_TIPO..HDLR_TIPO + ID_CAJA)) == Some(b"soun".as_slice());
        if es_sonido {
            pista = Some((trak, mdia));
            break;
        }
    }
    let (trak, mdia) = pista?;
    let mdhd = hija(mdia, b"mdhd")?;
    let escala_pista = escala(mdhd)?;
    // Frames de la pista en la tabla de muestras (retardo + audio + lo que
    // quede de relleno en la duración del último paquete).
    let frames_pista = duracion(mdhd).filter(|&d| d > 0).map(|d| a_frames(d, escala_pista, frecuencia));

    let edicion = hija(trak, b"edts").and_then(|e| hija(e, b"elst")).and_then(primera_edicion);
    let smpb = hija(moov, b"udta")
        .and_then(itunsmpb)
        .or_else(|| hija(trak, b"udta").and_then(itunsmpb))
        .and_then(|t| leer_itunsmpb(&t))
        // iTunes escribe todo ceros en archivos sin información.
        .filter(|&(r, _, n)| r > 0 || n > 0);

    let retardo_elst = edicion.map(|(_, inicio)| a_frames(inicio as u64, escala_pista, frecuencia));
    let validos_elst = match (edicion, escala_pelicula) {
        // Duración 0: «hasta el final» en algunos archivos.
        (Some((dur, _)), Some(ep)) if dur > 0 => {
            let n = a_frames(dur, ep, frecuencia);
            // Escala de película más gruesa que la frecuencia (ffmpeg: ms):
            // si la tabla de muestras acaba dentro del redondeo, es el final
            // exacto.
            let tolerancia = if ep < frecuencia { (frecuencia as u64).div_ceil(2 * ep as u64) + 1 } else { 0 };
            let tabla = frames_pista.and_then(|t| t.checked_sub(retardo_elst.unwrap_or(0)));
            match tabla {
                Some(t) if tolerancia > 0 && t.abs_diff(n) <= tolerancia => Some(t),
                _ => Some(n),
            }
        }
        _ => None,
    };
    let (retardo, fuente_r) = match (retardo_elst, smpb) {
        (Some(r), _) => (r, "elst"),
        (None, Some((r, _, _))) => (r, "iTunSMPB"),
        (None, None) => return None,
    };
    let (validos, fuente_v) = match (smpb, validos_elst) {
        (Some((_, _, n)), _) if n > 0 => (Some(n), "iTunSMPB"),
        (_, Some(n)) => (Some(n), "elst"),
        _ => (None, fuente_r),
    };
    // Una lista de ediciones que no recorta nada no cambia la reproducción.
    if retardo == 0 && validos.is_none() {
        return None;
    }
    let fuente = if fuente_r == fuente_v { fuente_r } else { "elst+iTunSMPB" };
    Some(Recorte { retardo, validos, fuente })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn caja(tipo: &[u8; 4], cuerpo: &[u8]) -> Vec<u8> {
        let mut v = ((cuerpo.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(tipo);
        v.extend_from_slice(cuerpo);
        v
    }

    fn mvhd(escala: u32) -> Vec<u8> {
        let mut c = vec![0u8; 100];
        c[12..16].copy_from_slice(&escala.to_be_bytes());
        caja(b"mvhd", &c)
    }

    fn mdia(escala: u32, manejador: &[u8; 4]) -> Vec<u8> {
        mdia_dur(escala, 0, manejador)
    }

    fn mdia_dur(escala: u32, dur: u32, manejador: &[u8; 4]) -> Vec<u8> {
        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&escala.to_be_bytes());
        mdhd[16..20].copy_from_slice(&dur.to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(manejador);
        let mut c = caja(b"mdhd", &mdhd);
        c.extend(caja(b"hdlr", &hdlr));
        caja(b"mdia", &c)
    }

    fn elst(ediciones: &[(u32, i32)]) -> Vec<u8> {
        let mut c = vec![0u8; 4];
        c.extend((ediciones.len() as u32).to_be_bytes());
        for &(d, i) in ediciones {
            c.extend(d.to_be_bytes());
            c.extend(i.to_be_bytes());
            c.extend(0x0001_0000u32.to_be_bytes());
        }
        caja(b"edts", &caja(b"elst", &c))
    }

    fn udta_smpb(texto: &str) -> Vec<u8> {
        let mut nombre = vec![0u8; 4];
        nombre.extend_from_slice(b"iTunSMPB");
        let mut dato = vec![0, 0, 0, 1, 0, 0, 0, 0];
        dato.extend_from_slice(texto.as_bytes());
        let mut libre = caja(b"mean", b"\0\0\0\0com.apple.iTunes");
        libre.extend(caja(b"name", &nombre));
        libre.extend(caja(b"data", &dato));
        let ilst = caja(b"ilst", &caja(b"----", &libre));
        let mut meta = vec![0u8; 4];
        meta.extend(caja(b"hdlr", &[0u8; 25]));
        meta.extend(ilst);
        caja(b"udta", &caja(b"meta", &meta))
    }

    #[test]
    fn elst_de_ffmpeg() {
        // Lo que escribe ffmpeg 6: película a 1000, pista a 44100, retardo
        // 1024, 7.3 s.
        let mut trak = elst(&[(7300, 1024)]);
        trak.extend(mdia(44100, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &trak));
        let r = analizar_moov(&moov, 44100).unwrap();
        assert_eq!(r, Recorte { retardo: 1024, validos: Some(321_930), fuente: "elst" });
    }

    #[test]
    fn elst_en_milisegundos_se_afina_con_la_tabla() {
        // ffmpeg, 200 017 frames: elst 4535 ms (199 993.5), mdhd 1024 +
        // 200 017 (el último paquete lleva su duración exacta).
        let mut trak = elst(&[(4535, 1024)]);
        trak.extend(mdia_dur(44100, 1024 + 200_017, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &trak));
        assert_eq!(analizar_moov(&moov, 44100).unwrap().validos, Some(200_017));
        // Tabla con el relleno entero (paquetes de 1024): fuera del
        // redondeo, manda la lista de ediciones.
        let mut trak = elst(&[(4535, 1024)]);
        trak.extend(mdia_dur(44100, 197 * 1024, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &trak));
        assert_eq!(analizar_moov(&moov, 44100).unwrap().validos, Some(199_994));
        // Escala de película = frecuencia (Apple): la lista es exacta.
        let mut trak = elst(&[(200_000, 2112)]);
        trak.extend(mdia_dur(44100, 2112 + 200_010, b"soun"));
        let mut moov = mvhd(44100);
        moov.extend(caja(b"trak", &trak));
        assert_eq!(analizar_moov(&moov, 44100).unwrap().validos, Some(200_000));
    }

    #[test]
    fn itunsmpb_exacto_manda_en_la_duracion() {
        // Apple: retardo 2112, relleno 0x1CC, 0x4E9AB frames.
        let mut trak = elst(&[(0x4E9AB, 2112)]);
        trak.extend(mdia(44100, b"soun"));
        let mut moov = mvhd(44100);
        moov.extend(caja(b"trak", &trak));
        moov.extend(udta_smpb(" 00000000 00000840 000001CC 000000000004E9AB 00000000 00000000"));
        let r = analizar_moov(&moov, 44100).unwrap();
        assert_eq!((r.retardo, r.validos), (2112, Some(0x4E9AB)));
        // Solo iTunSMPB (sin lista de ediciones).
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &mdia(44100, b"soun")));
        moov.extend(udta_smpb(" 00000000 00000840 000001CC 000000000004E9AB"));
        let r = analizar_moov(&moov, 44100).unwrap();
        assert_eq!(r, Recorte { retardo: 2112, validos: Some(0x4E9AB), fuente: "iTunSMPB" });
    }

    #[test]
    fn edicion_vacia_y_pista_de_video_se_saltan() {
        let mut video = elst(&[(5000, 0)]);
        video.extend(mdia(90000, b"vide"));
        let mut audio = elst(&[(100, -1), (2000, 1024)]);
        audio.extend(mdia(48000, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &video));
        moov.extend(caja(b"trak", &audio));
        let r = analizar_moov(&moov, 48000).unwrap();
        assert_eq!((r.retardo, r.validos), (1024, Some(96_000)));
    }

    #[test]
    fn sin_informacion_no_recorta() {
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &mdia(44100, b"soun")));
        assert_eq!(analizar_moov(&moov, 44100), None);
        // iTunSMPB a ceros (iTunes lo deja así cuando no sabe).
        moov.extend(udta_smpb(" 00000000 00000000 00000000 0000000000000000"));
        assert_eq!(analizar_moov(&moov, 44100), None);
        // ALAC: edición desde 0 hasta «el final».
        let mut trak = elst(&[(0, 0)]);
        trak.extend(mdia(44100, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &trak));
        assert_eq!(analizar_moov(&moov, 44100), None);
    }

    #[test]
    fn escala_de_pista_distinta_de_la_frecuencia() {
        let mut trak = elst(&[(1000, 2048)]);
        trak.extend(mdia(88200, b"soun"));
        let mut moov = mvhd(1000);
        moov.extend(caja(b"trak", &trak));
        let r = analizar_moov(&moov, 44100).unwrap();
        assert_eq!((r.retardo, r.validos), (1024, Some(44100)));
    }
}
