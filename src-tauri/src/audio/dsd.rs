//! DSD: archivos DSF (Sony), DFF (DSDIFF de Philips, sin comprimir o con
//! DST) y pistas de imágenes ISO de SACD (`sacd.rs`).
//!
//! Tres maneras de entregarlo al motor, que elige el motor (`motor.rs`):
//!
//! - **A PCM** (`Modo::Pcm`, la de partida): el flujo de 1 bit se filtra y
//!   diezma a PCM en coma flotante de 64 bits a 176.4 kHz (192 kHz en la
//!   familia de 48 kHz), con dos etapas de FIR de fase lineal con ventana de
//!   Kaiser y 150 dB de rechazo:
//!   1. Del flujo de bits a 352.8 kHz, con tablas por byte (cada byte aporta
//!      una suma precalculada de 8 coeficientes), así que cuesta lo mismo
//!      que un FIR corto aunque trabaje a 2.8–22.6 MHz. Protege de
//!      solapamiento la banda de 0 a 100 kHz.
//!   2. A 352.8 kHz, quita el ruido de conformado del DSD (que sube por
//!      encima de ~25 kHz en DSD64) y diezma a 176.4 kHz: plano hasta 25 kHz
//!      y 150 dB por debajo a 50 kHz en DSD64; 40/80 kHz en DSD128; 50 kHz y
//!      Nyquist en DSD256 y DSD512.
//!
//!   Ganancia +6 dB: el 0 dB de SACD (modulación del 50 %) queda en 0 dBFS.
//!   Un SACD puede llegar a +3 dB SACD; la señal es de coma flotante y no se
//!   recorta aquí: la protección del pico real del motor (o el preamp del
//!   PEQ) la deja por debajo de 0 dBTP. Es lo que pasa por el PEQ, y lo que
//!   el remodulador (`modulador.rs`) vuelve a llevar a DSD.
//!
//!   Con más de dos canales (SACD multicanal sin área estéreo) se mezcla a
//!   estéreo (ITU: centro y traseros a −3 dB, sin LFE) y se atenúa para que
//!   la suma nunca pueda pasar de la escala.
//!
//! - **DoP** (`Modo::Dop`, DSD over PCM v1.1): cada 16 bits de DSD de un
//!   canal van en una palabra de 24 bits a fs_dsd / 16 (176.4 kHz para
//!   DSD64), el byte más antiguo arriba. El byte alto (el marcador 0x05/0xFA
//!   alterno) lo pone el motor, que lleva la alternancia de una pista a otra
//!   en gapless. Para la salida es PCM entero de 24 bits y se entrega bit a
//!   bit: el DSD llega intacto al DAC. Solo sin ningún DSP.
//!
//! Internamente los bytes de DSD van un byte por canal con el bit más antiguo
//! en el bit 7 (MSB primero, como DFF, SACD y DoP). Los DSF de «1 bit por
//! muestra» guardan el LSB primero y se invierten al leer.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use super::cache_disenos::CacheDisenos;
use std::sync::Arc;

use super::dst::Dst;
use super::formato::{Bloque, Origen, TipoFuente, BITS_DOP};
use super::remuestreo::{coeficientes_paso_bajo, KAISER_BASE_LONGITUD_DB, KAISER_PENDIENTE_LONGITUD};
use super::sacd;

/// Byte de silencio de DSD (01101001: media cero). Una secuencia de ceros
/// sería −1 constante (continua a fondo de escala).
pub const SILENCIO: u8 = 0x69;
/// Marcadores de DoP v1.1, alternos en cada frame.
pub const DOP_MARCADORES: [u8; 2] = [0x05, 0xFA];

/// Ganancia de la conversión a PCM: +6 dB (0 dB SACD = 0 dBFS).
pub const GANANCIA: f64 = 2.0;
/// Rechazo de los filtros de la conversión, en dB.
const RECHAZO_DB: f64 = 150.0;
/// Bytes por canal que se leen de una vez (4096 = un bloque de DSF).
const TROZO: usize = 4096;
const FRECUENCIAS_DSD: std::ops::RangeInclusive<u32> = 2_822_400..=24_576_000;
const BASE_44_KHZ: u32 = 352_800;
const BASE_48_KHZ: u32 = 384_000;
/// Familias de frecuencias (44,1 y 48 kHz) y el PCM al que se convierte cada una.
pub(crate) const FAMILIA_44K1: u32 = 44_100;
const FAMILIA_48K: u32 = 48_000;
const PCM_44K1: u32 = 176_400;
const PCM_48K: u32 = 192_000;
/// DSD64 de cada familia (para saber cuánto ruido de conformado lleva).
pub(crate) const DSD64_44K1: u32 = 2_822_400;
pub(crate) const DSD64_48K: u32 = 3_072_000;
/// Canales como máximo (5.1).
const MAX_CANALES: u16 = 6;

// Contenedores DSF (little endian) y DFF (IFF, big endian): bloques con un
// identificador de 4 letras y un tamaño de 64 bits.
const ID_BLOQUE: usize = 4;
const CABECERA_BLOQUE: u64 = 12;
/// DSF, bloque «DSD »: tras el id, su tamaño (28), el del archivo y el
/// puntero a los metadatos.
const DSF_DSD_RESTO: usize = 24;
const DSF_TAM_DSD: u64 = 28;
const DSF_TAM_ARCHIVO: usize = 8;
const DSF_METADATOS: usize = 16;
/// DSF, bloque «fmt »: 52 bytes, 40 de cuerpo, y sus campos.
const DSF_TAM_FMT: u64 = 52;
const DSF_CUERPO_FMT: usize = 40;
const FMT_ID_FORMATO: usize = 4;
const FMT_CANALES: usize = 12;
const FMT_FRECUENCIA: usize = 16;
const FMT_BITS: usize = 20;
const FMT_MUESTRAS: usize = 24;
const FMT_BLOQUE: usize = 32;
/// DSF: bits por muestra admitidos (1: LSB primero; 8: MSB primero).
const DSF_BITS_LSB: u32 = 1;
const DSF_BITS_MSB: u32 = 8;
/// DFF: tras «FRM8», su tamaño y el tipo «DSD »; los bloques empiezan después.
const DFF_PRIMER_BLOQUE: u64 = 16;
/// DFF, campos de PROP: tipo («SND »), frecuencia, canales y compresión.
const DFF_TIPO: usize = 4;
const DFF_FS: usize = 4;
const DFF_CANALES: usize = 2;
const DFF_COMPRESION: usize = 4;
/// DFF con DST, bloque FRTE: cabecera, número de tramas (32 bits) y tramas
/// por segundo (16 bits).
const DFF_FRTE: usize = 18;
const FRTE_TRAMAS: usize = 12;
/// ID3 incrustada: de la cabecera (10 bytes) a 64 MiB.
const ID3_MIN: u64 = 10;
const ID3_MAX: u64 = 64 * 1024 * 1024;
const FIRMA_ID3: &[u8] = b"ID3";

// Conversión a PCM.
/// Etapa 1: plana hasta 100 kHz; rechaza desde la intermedia menos 100 kHz.
const ETAPA1_PASO_HZ: f64 = 100_000.0;
/// Etapa 2 (banda de paso, corte) según el DSD: DSD64, DSD128 y más.
const ETAPA2_DSD64: (f64, f64) = (25_000.0, 50_000.0);
const ETAPA2_DSD128: (f64, f64) = (40_000.0, 80_000.0);
const ETAPA2_MAS: (f64, f64) = (50_000.0, 100_000.0);
/// La banda de paso no pasa de esta fracción de Nyquist.
const PASO_MAX_NYQUIST: f64 = 0.72;
/// Diezmado de la etapa 2, como mucho.
const DIEZMADO_MAX: u32 = 4;
/// Capacidad inicial de la salida PCM: una muestra por cada tantos bytes de
/// DSD por canal (crece si hace falta).
const BYTES_POR_MUESTRA_RESERVA: usize = 4;
/// Valores de un byte (tablas de la etapa 1: una entrada por byte posible).
const VALORES_BYTE: usize = 1 << u8::BITS;

// DoP: 16 bits de DSD por palabra de 24 (el marcador en el byte alto).
pub(crate) const BITS_DSD_POR_PALABRA: u32 = 16;
/// Bytes de DSD (por canal) en cada frame de DoP.
const BYTES_DSD_POR_FRAME: usize = 2;
/// Desplazamiento del byte más antiguo y del siguiente en la palabra.
const DESPLAZA_BYTE_ALTO: u32 = 16;
pub(crate) const DESPLAZA_BYTE_MEDIO: u32 = 8;
/// El marcador va en el byte alto; los dos de DSD, debajo.
const DESPLAZA_MARCADOR: u32 = 24;
const MASCARA_DSD_DOP: u32 = 0x00FF_FF00;
/// Diseños de conversión que se guardan (frecuencia de DSD y de PCM).
const MAX_DISENOS: usize = 8;

/// Palabra DoP alineada a la izquierda (como las muestras de `Bloque::Entero`):
/// el marcador en el byte alto, debajo dos bytes de DSD (el más antiguo
/// primero) y el byte bajo a cero.
pub fn palabra_dop(marcador: u8, dsd: [u8; 2]) -> i32 {
    i32::from_be_bytes([marcador, dsd[0], dsd[1], 0])
}

/// Frecuencia de PCM a la que se convierte un DSD: 176.4 kHz (familia de
/// 44.1 kHz) o 192 kHz (familia de 48 kHz).
pub fn frecuencia_pcm(frecuencia_dsd: u32) -> u32 {
    if frecuencia_dsd % FAMILIA_44K1 == 0 {
        PCM_44K1
    } else {
        PCM_48K
    }
}

/// ¿Es un DSD (`.dsf`, `.dff`) o una pista de un ISO de SACD?
pub fn es_dsd(ruta: &Path) -> bool {
    sacd::pista_de(ruta).is_some()
        || matches!(
            ruta.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
            Some("dsf") | Some("dff")
        )
}

/// Nombre comercial de la frecuencia de DSD ("DSD64"...).
pub fn nombre(frecuencia_dsd: u32) -> String {
    let base = if frecuencia_dsd % FAMILIA_44K1 == 0 { FAMILIA_44K1 } else { FAMILIA_48K };
    format!("DSD{}", frecuencia_dsd / base)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contenedor {
    Dsf,
    Dff,
    /// DFF comprimido con DST.
    DffDst,
    Sacd,
}

/// Lo que dice la cabecera del archivo.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub contenedor: Contenedor,
    /// Frecuencia del flujo de 1 bit (2 822 400 en DSD64).
    pub frecuencia: u32,
    pub canales: u16,
    /// Muestras de 1 bit por canal.
    pub muestras: u64,
    /// Posición del primer byte de audio.
    inicio: u64,
    /// DSF: bytes por canal de cada bloque (4096). DFF: 1 (byte a byte).
    bloque: u64,
    /// DSF con «1 bit por muestra»: LSB primero.
    lsb_primero: bool,
    /// Etiqueta ID3v2 incrustada (posición, longitud), si la hay.
    pub id3: Option<(u64, u64)>,
    /// DFF con DST: fin del bloque `DST ` (para recorrer sus tramas).
    fin_dst: u64,
}

impl Info {
    /// Bytes de audio por canal.
    pub fn bytes_por_canal(&self) -> u64 {
        self.muestras.div_ceil(u8::BITS as u64)
    }

    pub fn duracion(&self) -> f64 {
        self.muestras as f64 / self.frecuencia as f64
    }

    pub fn nombre(&self) -> String {
        nombre(self.frecuencia)
    }

    /// Bytes por canal de una trama de 1/75 s (DST y SACD).
    fn bytes_trama(&self) -> usize {
        (self.frecuencia / sacd::TRAMAS_SEG / u8::BITS) as usize
    }
}

fn error(texto: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, texto.into())
}

fn leer_exacto<R: Read>(r: &mut R, n: usize) -> io::Result<Vec<u8>> {
    let mut v = vec![0u8; n];
    r.read_exact(&mut v)?;
    Ok(v)
}

fn u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
fn u16_be(b: &[u8]) -> u16 {
    u16::from_be_bytes(b[..2].try_into().unwrap())
}
fn u32_be(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}
fn u64_be(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

fn validar(frecuencia: u32, canales: u16) -> io::Result<()> {
    if canales == 0 || canales > MAX_CANALES {
        return Err(error(format!("DSD con {canales} canales no soportado")));
    }
    if !FRECUENCIAS_DSD.contains(&frecuencia) || (frecuencia % BASE_44_KHZ != 0 && frecuencia % BASE_48_KHZ != 0) {
        return Err(error(format!("Frecuencia de DSD no soportada: {frecuencia} Hz")));
    }
    Ok(())
}

/// Lee la cabecera de un DSF o un DFF.
pub fn leer_info<R: Read + Seek>(r: &mut R) -> io::Result<Info> {
    r.seek(SeekFrom::Start(0))?;
    let firma = leer_exacto(r, ID_BLOQUE)?;
    match &firma[..] {
        b"DSD " => info_dsf(r),
        b"FRM8" => info_dff(r),
        _ => Err(error("No es un archivo DSF ni DFF")),
    }
}

fn info_dsf<R: Read + Seek>(r: &mut R) -> io::Result<Info> {
    // Bloque «DSD »: tamaño (28), tamaño del archivo, puntero a metadatos.
    let c = leer_exacto(r, DSF_DSD_RESTO)?;
    let tam_dsd = u64_le(&c[0..]);
    let tam_archivo = u64_le(&c[DSF_TAM_ARCHIVO..]);
    let meta = u64_le(&c[DSF_METADATOS..]);
    r.seek(SeekFrom::Start(tam_dsd.max(DSF_TAM_DSD)))?;
    let f = leer_exacto(r, CABECERA_BLOQUE as usize)?;
    if &f[..ID_BLOQUE] != b"fmt " {
        return Err(error("DSF sin bloque fmt"));
    }
    let tam_fmt = u64_le(&f[ID_BLOQUE..]);
    let f = leer_exacto(r, DSF_CUERPO_FMT)?;
    let id_formato = u32_le(&f[FMT_ID_FORMATO..]);
    let canales = u32_le(&f[FMT_CANALES..]) as u16;
    let frecuencia = u32_le(&f[FMT_FRECUENCIA..]);
    let bits = u32_le(&f[FMT_BITS..]);
    let muestras = u64_le(&f[FMT_MUESTRAS..]);
    let bloque = u32_le(&f[FMT_BLOQUE..]) as u64;
    if id_formato != 0 {
        return Err(error("DSF comprimido no soportado"));
    }
    if bits != DSF_BITS_LSB && bits != DSF_BITS_MSB {
        return Err(error(format!("DSF con {bits} bits por muestra no válido")));
    }
    if bloque == 0 {
        return Err(error("DSF con bloques de 0 bytes"));
    }
    validar(frecuencia, canales)?;
    let pos_data = tam_dsd.max(DSF_TAM_DSD) + tam_fmt.max(DSF_TAM_FMT);
    r.seek(SeekFrom::Start(pos_data))?;
    let d = leer_exacto(r, CABECERA_BLOQUE as usize)?;
    if &d[..ID_BLOQUE] != b"data" {
        return Err(error("DSF sin bloque data"));
    }
    let inicio = pos_data + CABECERA_BLOQUE;
    let id3 = if meta > 0 && (tam_archivo == 0 || meta < tam_archivo) {
        let fin = if tam_archivo > meta { tam_archivo } else { r.seek(SeekFrom::End(0))? };
        Some((meta, fin.saturating_sub(meta)))
    } else {
        None
    };
    // Muestras de verdad: no más de lo que cabe en el bloque de datos.
    let tam_data = u64_le(&d[ID_BLOQUE..]).saturating_sub(CABECERA_BLOQUE);
    let por_canal_max = tam_data / canales as u64 / bloque * bloque * u8::BITS as u64;
    let muestras = if por_canal_max > 0 { muestras.min(por_canal_max) } else { muestras };
    Ok(Info { contenedor: Contenedor::Dsf, frecuencia, canales, muestras, inicio, bloque, lsb_primero: bits == DSF_BITS_LSB, id3, fin_dst: 0 })
}

fn info_dff<R: Read + Seek>(r: &mut R) -> io::Result<Info> {
    let c = leer_exacto(r, CABECERA_BLOQUE as usize)?;
    let tam_frm8 = u64_be(&c[0..]);
    if &c[std::mem::size_of::<u64>()..CABECERA_BLOQUE as usize] != b"DSD " {
        return Err(error("DFF sin forma DSD"));
    }
    let fin_archivo = r.seek(SeekFrom::End(0))?;
    let fin_frm8 = (CABECERA_BLOQUE + tam_frm8).min(fin_archivo);
    let mut pos = DFF_PRIMER_BLOQUE;
    let (mut frecuencia, mut canales, mut cmpr) = (0u32, 0u16, *b"DSD ");
    let mut datos: Option<(u64, u64)> = None;
    let mut dst: Option<(u64, u64)> = None;
    let mut id3 = None;
    while pos + CABECERA_BLOQUE <= fin_frm8 {
        r.seek(SeekFrom::Start(pos))?;
        let Ok(cab) = leer_exacto(r, CABECERA_BLOQUE as usize) else { break };
        let id = &cab[..ID_BLOQUE];
        let tam = u64_be(&cab[ID_BLOQUE..]);
        let cuerpo = pos + CABECERA_BLOQUE;
        match id {
            b"PROP" => {
                let tipo = leer_exacto(r, DFF_TIPO)?;
                if &tipo[..] != b"SND " {
                    return Err(error("DFF: bloque PROP que no es de sonido"));
                }
                let mut p = cuerpo + DFF_TIPO as u64;
                while p + CABECERA_BLOQUE <= cuerpo + tam {
                    r.seek(SeekFrom::Start(p))?;
                    let s = leer_exacto(r, CABECERA_BLOQUE as usize)?;
                    let tam_s = u64_be(&s[ID_BLOQUE..]);
                    match &s[..ID_BLOQUE] {
                        b"FS  " => frecuencia = u32_be(&leer_exacto(r, DFF_FS)?),
                        b"CHNL" => canales = u16_be(&leer_exacto(r, DFF_CANALES)?),
                        b"CMPR" => cmpr = leer_exacto(r, DFF_COMPRESION)?[..DFF_COMPRESION].try_into().unwrap(),
                        _ => {}
                    }
                    p += CABECERA_BLOQUE + tam_s + (tam_s & 1);
                }
            }
            b"DSD " => datos = Some((cuerpo, tam.min(fin_archivo.saturating_sub(cuerpo)))),
            b"DST " => dst = Some((cuerpo, tam.min(fin_archivo.saturating_sub(cuerpo)))),
            b"ID3 " => id3 = Some((cuerpo, tam)),
            _ => {}
        }
        pos = cuerpo + tam + (tam & 1);
    }
    validar(frecuencia, canales)?;
    if &cmpr == b"DST " {
        let (inicio, tam) = dst.ok_or_else(|| error("DFF con DST sin datos"))?;
        // FRTE: número de tramas.
        r.seek(SeekFrom::Start(inicio))?;
        let f = leer_exacto(r, DFF_FRTE)?;
        if &f[..ID_BLOQUE] != b"FRTE" {
            return Err(error("DFF con DST sin bloque FRTE"));
        }
        let tramas = u32_be(&f[FRTE_TRAMAS..]) as u64;
        let por_trama = (frecuencia / sacd::TRAMAS_SEG) as u64;
        return Ok(Info {
            contenedor: Contenedor::DffDst,
            frecuencia,
            canales,
            muestras: tramas * por_trama,
            inicio: inicio + CABECERA_BLOQUE + u64_be(&f[ID_BLOQUE..]),
            bloque: 1,
            lsb_primero: false,
            id3,
            fin_dst: inicio + tam,
        });
    }
    if &cmpr != b"DSD " {
        return Err(error("DFF con una compresión desconocida"));
    }
    let (inicio, tam) = datos.ok_or_else(|| error("DFF sin datos de audio"))?;
    let muestras = tam / canales as u64 * u8::BITS as u64;
    Ok(Info { contenedor: Contenedor::Dff, frecuencia, canales, muestras, inicio, bloque: 1, lsb_primero: false, id3, fin_dst: 0 })
}

/// Información de una pista DSD (archivo o pista de ISO), para la biblioteca.
pub fn info_de(ruta: &Path) -> Option<Info> {
    if let Some((iso, n)) = sacd::pista_de(ruta) {
        let d = sacd::disco(&iso).ok()?;
        let p = d.pistas.iter().find(|p| p.numero == n)?;
        return Some(info_sacd(&d, p));
    }
    let mut f = File::open(ruta).ok()?;
    leer_info(&mut f).ok()
}

fn info_sacd(d: &sacd::Disco, p: &sacd::Pista) -> Info {
    Info {
        contenedor: Contenedor::Sacd,
        frecuencia: sacd::FRECUENCIA,
        canales: d.canales,
        muestras: p.tramas as u64 * (sacd::FRECUENCIA / sacd::TRAMAS_SEG) as u64,
        inicio: 0,
        bloque: 1,
        lsb_primero: false,
        id3: None,
        fin_dst: 0,
    }
}

/// Lee una etiqueta ID3v2 incrustada (DSF; algunos DFF la llevan).
pub fn leer_id3(ruta: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(ruta).ok()?;
    let info = leer_info(&mut f).ok()?;
    let (pos, tam) = info.id3?;
    if !(ID3_MIN..=ID3_MAX).contains(&tam) {
        return None;
    }
    f.seek(SeekFrom::Start(pos)).ok()?;
    let v = leer_exacto(&mut f, tam as usize).ok()?;
    (&v[..FIRMA_ID3.len()] == FIRMA_ID3).then_some(v)
}

/// Origen de los bytes de DSD.
enum Fuente {
    /// DSF o DFF sin comprimir: se lee directamente donde toque.
    Directa { archivo: File, crudo: Vec<u8> },
    /// DFF con DST: tramas `DSTF`, decodificadas una a una.
    Dst { archivo: File, dst: Dst, indice: Vec<(u64, u32)>, siguiente: usize },
    /// Pista de un ISO de SACD.
    Sacd(Box<sacd::LectorPista<File>>),
}

/// Lector de los bytes de DSD, por canal, en el formato interno (MSB primero).
pub struct Lector {
    fuente: Fuente,
    pub info: Info,
    /// Siguiente byte por canal que se va a leer.
    pos: u64,
    /// Fuentes por tramas: la trama decodificada en curso (intercalada) y
    /// cuántos bytes por canal se han entregado ya de ella.
    trama: Vec<u8>,
    en_trama: usize,
    /// Tramas DST dañadas (se oyen como silencio).
    pub errores: u64,
}

/// Índice de las tramas de un DFF con DST: posición y tamaño de cada `DSTF`.
fn indice_dst(archivo: &mut File, info: &Info) -> io::Result<Vec<(u64, u32)>> {
    let mut v = Vec::new();
    let mut pos = info.inicio;
    let mut cab = [0u8; CABECERA_BLOQUE as usize];
    while pos + CABECERA_BLOQUE <= info.fin_dst {
        archivo.seek(SeekFrom::Start(pos))?;
        if archivo.read_exact(&mut cab).is_err() {
            break;
        }
        let tam = u64_be(&cab[ID_BLOQUE..]);
        if &cab[..ID_BLOQUE] == b"DSTF" {
            v.push((pos + CABECERA_BLOQUE, tam.min(u32::MAX as u64) as u32));
        }
        pos += CABECERA_BLOQUE + tam + (tam & 1);
    }
    Ok(v)
}

impl Lector {
    pub fn abrir(ruta: &Path) -> Result<Self, String> {
        if let Some((iso, n)) = sacd::pista_de(ruta) {
            let f = File::open(&iso).map_err(|e| format!("No se puede abrir {}: {e}", iso.display()))?;
            let l = sacd::LectorPista::new(f, n).map_err(|e| format!("{}: {e}", iso.display()))?;
            let info = info_sacd(&l.disco, &l.pista);
            return Ok(Lector { fuente: Fuente::Sacd(Box::new(l)), info, pos: 0, trama: Vec::new(), en_trama: 0, errores: 0 });
        }
        let mut archivo = File::open(ruta).map_err(|e| format!("No se puede abrir {}: {e}", ruta.display()))?;
        let info = leer_info(&mut archivo).map_err(|e| format!("{}: {e}", ruta.display()))?;
        let fuente = if info.contenedor == Contenedor::DffDst {
            let indice = indice_dst(&mut archivo, &info).map_err(|e| format!("{}: {e}", ruta.display()))?;
            let dst = Dst::new(info.canales as usize, info.bytes_trama())?;
            Fuente::Dst { archivo, dst, indice, siguiente: 0 }
        } else {
            Fuente::Directa { archivo, crudo: Vec::new() }
        };
        Ok(Lector { fuente, info, pos: 0, trama: Vec::new(), en_trama: 0, errores: 0 })
    }

    pub fn buscar(&mut self, byte: u64) -> io::Result<()> {
        self.pos = byte.min(self.info.bytes_por_canal());
        let bt = self.info.bytes_trama() as u64;
        let (k, resto) = (self.pos / bt, (self.pos % bt) as usize);
        match &mut self.fuente {
            Fuente::Directa { .. } => return Ok(()),
            Fuente::Dst { siguiente, .. } => *siguiente = k as usize,
            Fuente::Sacd(l) => l.ir_a(k as u32)?,
        }
        // Se decodifica la trama donde cae y se salta lo anterior.
        self.trama.clear();
        self.en_trama = 0;
        if resto > 0 && self.siguiente_trama()? {
            self.en_trama = resto;
        }
        Ok(())
    }

    /// Decodifica la trama siguiente en `self.trama`. `false` si no hay más.
    fn siguiente_trama(&mut self) -> io::Result<bool> {
        self.en_trama = 0;
        match &mut self.fuente {
            Fuente::Directa { .. } => Ok(false),
            Fuente::Dst { archivo, dst, indice, siguiente } => {
                let Some(&(pos, tam)) = indice.get(*siguiente) else { return Ok(false) };
                *siguiente += 1;
                let mut datos = vec![0u8; tam as usize];
                archivo.seek(SeekFrom::Start(pos))?;
                leer_lo_que_haya(archivo, &mut datos, 0)?;
                if dst.decodificar(&datos, &mut self.trama).is_err() {
                    self.errores += 1;
                }
                Ok(true)
            }
            Fuente::Sacd(l) => {
                let r = l.trama(&mut self.trama)?.is_some();
                self.errores = l.errores_dst;
                Ok(r)
            }
        }
    }

    /// Lee hasta `max` bytes por canal en `salida` (un vector por canal, se
    /// vacían antes). Devuelve los bytes por canal leídos; 0 al final.
    pub fn leer(&mut self, max: usize, salida: &mut [Vec<u8>]) -> io::Result<usize> {
        let canales = self.info.canales as usize;
        for s in salida.iter_mut() {
            s.clear();
        }
        let quedan = self.info.bytes_por_canal().saturating_sub(self.pos);
        if quedan == 0 {
            return Ok(0);
        }
        let n = match &mut self.fuente {
            Fuente::Directa { archivo, crudo } => match self.info.contenedor {
                Contenedor::Dsf => {
                    // Hasta el final del bloque en curso: `bloque` bytes de
                    // cada canal seguidos.
                    let bloque = self.info.bloque;
                    let en_bloque = self.pos % bloque;
                    let n = (bloque - en_bloque).min(quedan).min(max as u64) as usize;
                    let principio = self.info.inicio + (self.pos / bloque) * bloque * canales as u64;
                    let desde = principio + en_bloque;
                    let largo = (canales as u64 - 1) * bloque + n as u64;
                    crudo.resize(largo as usize, 0);
                    archivo.seek(SeekFrom::Start(desde))?;
                    leer_lo_que_haya(archivo, crudo, SILENCIO)?;
                    for (c, s) in salida.iter_mut().enumerate().take(canales) {
                        let a = c * bloque as usize;
                        let trozo = &crudo[a..a + n];
                        if self.info.lsb_primero {
                            s.extend(trozo.iter().map(|&b| b.reverse_bits()));
                        } else {
                            s.extend_from_slice(trozo);
                        }
                    }
                    n
                }
                _ => {
                    let n = quedan.min(max as u64) as usize;
                    crudo.resize(n * canales, 0);
                    archivo.seek(SeekFrom::Start(self.info.inicio + self.pos * canales as u64))?;
                    leer_lo_que_haya(archivo, crudo, SILENCIO)?;
                    for (c, s) in salida.iter_mut().enumerate().take(canales) {
                        s.extend(crudo.iter().skip(c).step_by(canales));
                    }
                    n
                }
            },
            _ => {
                let bt = self.info.bytes_trama();
                if (self.trama.is_empty() || self.en_trama >= bt) && !self.siguiente_trama()? {
                    // Faltan tramas (archivo truncado): silencio hasta el final.
                    self.trama.clear();
                    self.trama.resize(bt * canales, SILENCIO);
                }
                let n = (bt - self.en_trama).min(quedan as usize).min(max);
                for (c, s) in salida.iter_mut().enumerate().take(canales) {
                    s.extend((self.en_trama..self.en_trama + n).map(|i| self.trama[i * canales + c]));
                }
                self.en_trama += n;
                n
            }
        };
        self.pos += n as u64;
        Ok(n)
    }
}

/// Lee todo lo posible; lo que falte (archivo truncado) queda con `relleno`.
fn leer_lo_que_haya<R: Read + ?Sized>(r: &mut R, buf: &mut [u8], relleno: u8) -> io::Result<()> {
    let mut hecho = 0;
    while hecho < buf.len() {
        match r.read(&mut buf[hecho..]) {
            Ok(0) => break,
            Ok(n) => hecho += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    buf[hecho..].fill(relleno);
    Ok(())
}

// ---------------------------------------------------------------------------
// Conversión a PCM
// ---------------------------------------------------------------------------


/// Filtro FIR de fase lineal (sinc con ventana de Kaiser), longitud impar.
/// `paso` y `corte` en Hz, `fs` la frecuencia a la que trabaja.
fn paso_bajo(paso: f64, corte: f64, fs: f64, rechazo_db: f64, ganancia: f64, multiplo: usize) -> Vec<f64> {
    let transicion = (corte - paso) / fs;
    let n = ((rechazo_db - KAISER_BASE_LONGITUD_DB) / (KAISER_PENDIENTE_LONGITUD * 2.0 * std::f64::consts::PI * transicion)).ceil() as usize;
    // Longitud múltiplo de `multiplo` (tablas por byte); impar si es 1.
    let n = if multiplo > 1 { n.div_ceil(multiplo) * multiplo } else { n | 1 };
    coeficientes_paso_bajo(n, (paso + corte) / 2.0 / fs, rechazo_db, ganancia)
}

/// Diseño de la conversión para una frecuencia de DSD y una de PCM.
pub struct Diseno {
    /// Bytes de DSD por muestra de la frecuencia intermedia (352.8 kHz).
    bytes_por_muestra: usize,
    /// Tablas de la etapa 1: `tablas[k][b]` = aportación del byte `b` que
    /// está `k` bytes atrás (k = 0 el más reciente).
    tablas: Vec<[f64; VALORES_BYTE]>,
    /// Etapa 1 (con los ceros de alineación), de la que salen las tablas.
    #[allow(dead_code)]
    h1: Vec<f64>,
    /// Etapa 2 a la frecuencia intermedia.
    h2: Vec<f64>,
    /// Diezmado de la etapa 2 (1, 2 o 4).
    diezmado: usize,
    /// Retardo total, en muestras de la frecuencia intermedia.
    retardo: usize,
    pub frecuencia_pcm: u32,
    /// Banda de paso de la etapa 2, en Hz (para la ruta de señal).
    pub banda_hz: f64,
}

impl Diseno {
    fn nuevo(frecuencia_dsd: u32, frecuencia_pcm: u32) -> Diseno {
        // Intermedia: 352.8 kHz (o 384 kHz para la familia de 48 kHz).
        let intermedia = if frecuencia_dsd % BASE_44_KHZ == 0 { BASE_44_KHZ } else { BASE_48_KHZ };
        let pcm = frecuencia_pcm;
        let bytes_por_muestra = (frecuencia_dsd / intermedia / u8::BITS) as usize;
        let fs1 = frecuencia_dsd as f64;
        // Etapa 1: plana hasta 100 kHz, rechazo desde fi − 100 kHz (lo que
        // se solapa cae por encima de 100 kHz y lo quita la etapa 2).
        let h1 = paso_bajo(ETAPA1_PASO_HZ, intermedia as f64 - ETAPA1_PASO_HZ, fs1, RECHAZO_DB, 1.0, u8::BITS as usize);
        // Retardo de la etapa 1 hasta la muestra intermedia: el bit más
        // reciente es el último del grupo (−1) y el centro del FIR está a
        // (L − 1) / 2 bits. Se añaden ceros delante (retraso de bits
        // enteros) para que sea un número entero de muestras intermedias, y
        // detrás para que la longitud siga siendo múltiplo de 8: así la
        // salida queda alineada en el tiempo a menos de medio bit.
        let bits_muestra = u8::BITS as usize * bytes_por_muestra;
        let b0 = 1.0 + (h1.len() as f64 - 1.0) / 2.0;
        let delante = ((b0 / bits_muestra as f64).ceil() * bits_muestra as f64 - b0).round() as usize;
        let bits_byte = u8::BITS as usize;
        let detras = (bits_byte - (h1.len() + delante) % bits_byte) % bits_byte;
        let h1: Vec<f64> = std::iter::repeat_n(0.0, delante).chain(h1).chain(std::iter::repeat_n(0.0, detras)).collect();
        let retardo1 = ((b0 + delante as f64) / bits_muestra as f64).round() as usize;
        let tablas = h1
            .chunks(bits_byte)
            .map(|c| {
                let mut t = [0.0f64; VALORES_BYTE];
                for (b, v) in t.iter_mut().enumerate() {
                    // Bit p (0 = LSB, el más reciente del byte) ↔ h[8k + p].
                    *v = (0..bits_byte).map(|p| if b >> p & 1 == 1 { c[p] } else { -c[p] }).sum();
                }
                t
            })
            .collect::<Vec<_>>();
        // Etapa 2: según cuánto ruido de conformado tenga el DSD.
        let multiplo = frecuencia_dsd / if frecuencia_dsd % FAMILIA_44K1 == 0 { DSD64_44K1 } else { DSD64_48K };
        let (mut paso, mut corte) = match multiplo {
            1 => ETAPA2_DSD64,
            2 => ETAPA2_DSD128,
            _ => ETAPA2_MAS,
        };
        let diezmado = (intermedia / pcm.max(1)).clamp(1, DIEZMADO_MAX) as usize;
        let nyquist = intermedia as f64 / diezmado as f64 / 2.0;
        corte = f64::min(corte, nyquist);
        paso = f64::min(paso, PASO_MAX_NYQUIST * nyquist);
        let h2 = paso_bajo(paso, corte, intermedia as f64, RECHAZO_DB, GANANCIA, 1);
        // Retardo total en muestras intermedias (etapa 1 + centro de h2),
        // menos un diezmado: la salida número e del diezmador sale en la
        // intermedia D·(e + 1) (ver `DecodificadorDsd::empezar_en`).
        let retardo = (retardo1 + (h2.len() - 1) / 2).saturating_sub(diezmado);
        Diseno { bytes_por_muestra, h1, tablas, h2, diezmado, retardo, frecuencia_pcm: intermedia / diezmado as u32, banda_hz: paso }
    }

}

/// Diseños ya calculados (las tablas de DSD512 tardan unos milisegundos).
pub(crate) fn diseno(frecuencia_dsd: u32, frecuencia_pcm: u32) -> Arc<Diseno> {
    static CACHE: CacheDisenos<(u32, u32), Diseno> = CacheDisenos::nueva(MAX_DISENOS);
    CACHE.obtener((frecuencia_dsd, frecuencia_pcm), || Diseno::nuevo(frecuencia_dsd, frecuencia_pcm))
}

/// Estado de la conversión de un canal.
struct Canal {
    /// Últimos bytes de DSD, duplicados (anillo sin comprobaciones de borde).
    bytes: Vec<u8>,
    pos_b: usize,
    /// Últimas muestras de la etapa 1, duplicadas.
    medias: Vec<f64>,
    pos_m: usize,
}

/// Conversor de DSD a PCM (`f64` intercalado).
pub struct Conversor {
    d: Arc<Diseno>,
    canales: Vec<Canal>,
    /// Bytes recibidos desde la última muestra intermedia.
    fase_bytes: usize,
    /// Muestras intermedias desde la última de salida.
    fase_salida: usize,
}

impl Conversor {
    pub(crate) fn new(d: Arc<Diseno>, canales: usize) -> Self {
        let k = d.tablas.len();
        let l2 = d.h2.len();
        let canales = (0..canales)
            .map(|_| Canal { bytes: vec![SILENCIO; 2 * k], pos_b: 0, medias: vec![0.0; 2 * l2], pos_m: 0 })
            .collect();
        Conversor { d, canales, fase_bytes: 0, fase_salida: 0 }
    }

    /// Procesa `n` bytes por canal (`entrada[c][..n]`) y añade a `salida`
    /// las muestras intercaladas que salgan.
    pub(crate) fn procesar(&mut self, entrada: &[Vec<u8>], n: usize, salida: &mut Vec<f64>) {
        let d = &*self.d;
        let k = d.tablas.len();
        let l2 = d.h2.len();
        let canales = self.canales.len();
        for i in 0..n {
            for (c, canal) in self.canales.iter_mut().enumerate() {
                let b = entrada.get(c).and_then(|v| v.get(i)).copied().unwrap_or(SILENCIO);
                canal.pos_b = if canal.pos_b == 0 { k - 1 } else { canal.pos_b - 1 };
                canal.bytes[canal.pos_b] = b;
                canal.bytes[canal.pos_b + k] = b;
            }
            self.fase_bytes += 1;
            if self.fase_bytes < d.bytes_por_muestra {
                continue;
            }
            self.fase_bytes = 0;
            // Muestra intermedia: etapa 1 por tablas.
            self.fase_salida += 1;
            let emitir = self.fase_salida >= d.diezmado;
            if emitir {
                self.fase_salida = 0;
            }
            for c in 0..canales {
                let canal = &mut self.canales[c];
                let recientes = &canal.bytes[canal.pos_b..canal.pos_b + k];
                let mut m = 0.0;
                for (t, &b) in d.tablas.iter().zip(recientes) {
                    m += t[b as usize];
                }
                canal.pos_m = if canal.pos_m == 0 { l2 - 1 } else { canal.pos_m - 1 };
                canal.medias[canal.pos_m] = m;
                canal.medias[canal.pos_m + l2] = m;
                if emitir {
                    let v = &canal.medias[canal.pos_m..canal.pos_m + l2];
                    salida.push(v.iter().zip(&d.h2).map(|(a, b)| a * b).sum());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Decodificador
// ---------------------------------------------------------------------------

/// Cómo se entrega el DSD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modo {
    /// Convertido a PCM en coma flotante (para el PEQ, el remodulador o una
    /// salida PCM).
    Pcm,
    /// Palabras DoP sin marcador: PCM entero de 24 bits a fs_dsd / 16.
    Dop,
}

/// Mezcla a estéreo de 5 o 6 canales (L, R, C, [LFE], Ls, Rs): centro y
/// traseros a −3 dB, sin LFE, con la suma normalizada para no pasar nunca
/// de la escala (conservador: baja ~7.7 dB).
fn mezcla_estereo(canales: usize) -> Option<Vec<[f64; 2]>> {
    let k = std::f64::consts::FRAC_1_SQRT_2;
    let n = 1.0 / (1.0 + 2.0 * k);
    let m = match canales {
        1 | 2 => return None,
        3 => vec![[1.0, 0.0], [0.0, 1.0], [k, k]],
        4 => vec![[1.0, 0.0], [0.0, 1.0], [k, 0.0], [0.0, k]],
        5 => vec![[1.0, 0.0], [0.0, 1.0], [k, k], [k, 0.0], [0.0, k]],
        _ => vec![[1.0, 0.0], [0.0, 1.0], [k, k], [0.0, 0.0], [k, 0.0], [0.0, k]],
    };
    Some(m.into_iter().map(|[a, b]| [a * n, b * n]).collect())
}

pub struct DecodificadorDsd {
    lector: Lector,
    modo: Modo,
    origen: Origen,
    conversor: Option<Conversor>,
    mezcla: Option<Vec<[f64; 2]>>,
    entrada: Vec<Vec<u8>>,
    /// Muestras de salida a tirar (retardo del filtro, precarga tras buscar).
    descartar: u64,
    /// Muestras de salida que faltan por entregar hasta el final de la pista.
    restantes: u64,
    /// Ya se leyó todo el archivo: se completa con silencio.
    agotado: bool,
}

impl DecodificadorDsd {
    /// Abre en modo PCM (el que admite el PEQ y el análisis de picos).
    pub fn abrir(ruta: &Path) -> Result<Self, String> {
        let lector = Lector::abrir(ruta)?;
        let canales = lector.info.canales as usize;
        let mut dec = DecodificadorDsd {
            origen: Origen::default(),
            lector,
            modo: Modo::Pcm,
            conversor: None,
            mezcla: mezcla_estereo(canales),
            entrada: vec![Vec::with_capacity(TROZO); canales],
            descartar: 0,
            restantes: 0,
            agotado: false,
        };
        dec.poner_modo(Modo::Pcm);
        Ok(dec)
    }

    fn poner_modo(&mut self, modo: Modo) {
        let info = self.lector.info.clone();
        self.modo = modo;
        self.origen = match modo {
            Modo::Pcm => Origen {
                frecuencia: frecuencia_pcm(info.frecuencia),
                canales: if self.mezcla.is_some() { 2 } else { info.canales },
                tipo: TipoFuente::Flotante { con_perdida: false },
                codec: info.nombre(),
                dsd: Some(info.frecuencia),
                dop: false,
            },
            Modo::Dop => Origen {
                frecuencia: info.frecuencia / BITS_DSD_POR_PALABRA,
                canales: info.canales,
                tipo: TipoFuente::Entera { bits: BITS_DOP },
                codec: format!("{} DoP", info.nombre()),
                dsd: Some(info.frecuencia),
                dop: true,
            },
        };
        self.empezar_en(0);
    }

    /// ¿Se puede mandar intacto por DoP? (mono o estéreo)
    pub fn admite_dop(&self) -> bool {
        self.lector.info.canales <= 2
    }

    /// Pasa a entregar palabras DoP (desde el principio). `false` si no se
    /// puede (más de dos canales).
    pub fn a_dop(&mut self) -> bool {
        if !self.admite_dop() {
            return false;
        }
        self.poner_modo(Modo::Dop);
        true
    }

    pub fn origen(&self) -> &Origen {
        &self.origen
    }

    pub fn info(&self) -> &Info {
        &self.lector.info
    }

    pub fn modo(&self) -> Modo {
        self.modo
    }

    /// Tramas DST dañadas hasta ahora.
    pub fn errores(&self) -> u64 {
        self.lector.errores
    }

    /// Muestras de salida de la pista entera.
    fn total_salida(&self) -> u64 {
        let info = &self.lector.info;
        (info.muestras as u128 * self.origen.frecuencia as u128 / info.frecuencia as u128) as u64
    }

    pub fn duracion(&self) -> f64 {
        self.lector.info.duracion()
    }

    /// Banda de paso de la conversión a PCM, si convierte.
    pub fn banda_hz(&self) -> Option<f64> {
        self.conversor.as_ref().map(|c| c.d.banda_hz)
    }

    /// Prepara la entrega desde la muestra de salida `n`.
    fn empezar_en(&mut self, n: u64) {
        let total = self.total_salida();
        let n = n.min(total);
        self.restantes = total - n;
        self.agotado = false;
        let r = match self.modo {
            Modo::Dop => {
                // 2 bytes por canal y muestra.
                self.descartar = 0;
                self.conversor = None;
                self.lector.buscar(n * 2)
            }
            Modo::Pcm => {
                let info = self.lector.info.clone();
                let d = diseno(info.frecuencia, frecuencia_pcm(info.frecuencia));
                let diezmado = d.diezmado as u64;
                let k_muestras = (d.tablas.len() as u64).div_ceil(d.bytes_por_muestra as u64);
                // Muestras intermedias de precarga para que los filtros estén
                // llenos de audio real (no del silencio inicial).
                let intermedia = n * diezmado;
                let precarga = (k_muestras + d.h2.len() as u64).div_ceil(diezmado) * diezmado;
                let desde = intermedia.saturating_sub(precarga);
                // Se tira hasta que la salida corresponde a `n`.
                let tirar_intermedias = intermedia - desde + d.retardo as u64;
                // La primera muestra que se emite es la intermedia número
                // `diezmado` (la fase empieza en 0).
                self.descartar = tirar_intermedias / diezmado;
                let mut c = Conversor::new(d.clone(), info.canales as usize);
                // Ajuste fino de la fase del diezmado.
                c.fase_salida = (tirar_intermedias % diezmado) as usize;
                self.conversor = Some(c);
                self.lector.buscar(desde * d.bytes_por_muestra as u64)
            }
        };
        if let Err(e) = r {
            eprintln!("dsd: no se pudo buscar: {e}");
        }
    }

    /// Busca con precisión de muestra de salida. Devuelve los segundos.
    pub fn buscar(&mut self, segundos: f64) -> Result<f64, String> {
        let fs = self.origen.frecuencia as f64;
        let n = (segundos.max(0.0) * fs).round() as u64;
        self.empezar_en(n);
        Ok(n.min(self.total_salida()) as f64 / fs)
    }

    /// Siguiente bloque, o `None` al final.
    pub fn siguiente(&mut self) -> Result<Option<Bloque>, String> {
        let canales = self.lector.info.canales as usize;
        loop {
            if self.restantes == 0 {
                return Ok(None);
            }
            let n = if self.agotado {
                // Cola de los filtros: silencio de DSD.
                for e in &mut self.entrada {
                    e.clear();
                    e.resize(TROZO, SILENCIO);
                }
                TROZO
            } else {
                let n = self.lector.leer(TROZO, &mut self.entrada).map_err(|e| format!("Error leyendo el DSD: {e}"))?;
                if n == 0 {
                    self.agotado = true;
                    continue;
                }
                n
            };
            match self.modo {
                Modo::Dop => {
                    // Un byte suelto al final (DSD de longitud impar): se
                    // completa con silencio.
                    if n % BYTES_DSD_POR_FRAME == 1 {
                        self.entrada.iter_mut().for_each(|e| e.push(SILENCIO));
                    }
                    let frames = n.div_ceil(BYTES_DSD_POR_FRAME).min(self.restantes as usize);
                    let mut v = Vec::with_capacity(frames * canales);
                    for i in 0..frames {
                        for e in &self.entrada {
                            v.push(((e[BYTES_DSD_POR_FRAME * i] as u32) << DESPLAZA_BYTE_ALTO | (e[BYTES_DSD_POR_FRAME * i + 1] as u32) << DESPLAZA_BYTE_MEDIO) as i32);
                        }
                    }
                    self.restantes -= frames as u64;
                    if v.is_empty() {
                        continue;
                    }
                    return Ok(Some(Bloque::Entero(v)));
                }
                Modo::Pcm => {
                    let mut v = Vec::with_capacity(n * canales / BYTES_POR_MUESTRA_RESERVA + canales);
                    self.conversor.as_mut().expect("conversor").procesar(&self.entrada, n, &mut v);
                    if let Some(m) = &self.mezcla {
                        v = v.chunks_exact(canales).flat_map(|f| {
                            let (mut l, mut r) = (0.0, 0.0);
                            for (x, [a, b]) in f.iter().zip(m) {
                                l += x * a;
                                r += x * b;
                            }
                            [l, r]
                        }).collect();
                    }
                    let sal = self.origen.canales as usize;
                    let mut frames = v.len() / sal;
                    if self.descartar > 0 {
                        let q = self.descartar.min(frames as u64) as usize;
                        v.drain(..q * sal);
                        self.descartar -= q as u64;
                        frames -= q;
                    }
                    if frames as u64 > self.restantes {
                        frames = self.restantes as usize;
                        v.truncate(frames * sal);
                    }
                    self.restantes -= frames as u64;
                    if frames == 0 {
                        continue;
                    }
                    return Ok(Some(Bloque::Flotante(v)));
                }
            }
        }
    }
}

/// Pone el marcador DoP en palabras (intercaladas, `canales` por frame):
/// alterna 0x05 / 0xFA en cada frame, siguiendo desde `ultimo_fa`.
pub fn sellar_dop(v: &mut [i32], canales: usize, ultimo_fa: &mut bool) {
    for frame in v.chunks_mut(canales.max(1)) {
        *ultimo_fa = !*ultimo_fa;
        let m = (DOP_MARCADORES[*ultimo_fa as usize] as u32) << DESPLAZA_MARCADOR;
        for w in frame {
            *w = ((*w as u32 & MASCARA_DSD_DOP) | m) as i32;
        }
    }
}

#[cfg(test)]
pub(crate) mod pruebas {
    use super::*;

    /// Modulador sigma-delta de 2.º orden (solo para pruebas): estable
    /// con |x| < 0.7; bits MSB primero.
    pub(crate) fn modular(x: &[f64]) -> Vec<u8> {
        let (mut i1, mut i2) = (0.0f64, 0.0f64);
        let mut bits = Vec::with_capacity(x.len().div_ceil(8));
        let mut byte = 0u8;
        for (i, &v) in x.iter().enumerate() {
            let q = if i2 >= 0.0 { 1.0 } else { -1.0 };
            byte = byte << 1 | (q > 0.0) as u8;
            if i % 8 == 7 {
                bits.push(byte);
                byte = 0;
            }
            i1 += v - q;
            i2 += i1 - q;
        }
        bits
    }

    pub(crate) fn dsf(frecuencia: u32, canales: &[Vec<u8>], lsb: bool) -> Vec<u8> {
        let bloque = 4096usize;
        let n = canales[0].len();
        let bloques = n.div_ceil(bloque);
        let mut datos = Vec::new();
        for b in 0..bloques {
            for c in canales {
                for i in 0..bloque {
                    let v = c.get(b * bloque + i).copied().unwrap_or(0);
                    datos.push(if lsb { v.reverse_bits() } else { v });
                }
            }
        }
        let mut f = Vec::new();
        f.extend(b"DSD ");
        f.extend(28u64.to_le_bytes());
        f.extend((28 + 52 + 12 + datos.len() as u64).to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.extend(b"fmt ");
        f.extend(52u64.to_le_bytes());
        f.extend(1u32.to_le_bytes());
        f.extend(0u32.to_le_bytes());
        f.extend(2u32.to_le_bytes());
        f.extend((canales.len() as u32).to_le_bytes());
        f.extend(frecuencia.to_le_bytes());
        f.extend((if lsb { 1u32 } else { 8 }).to_le_bytes());
        f.extend((n as u64 * 8).to_le_bytes());
        f.extend((bloque as u32).to_le_bytes());
        f.extend(0u32.to_le_bytes());
        f.extend(b"data");
        f.extend((12 + datos.len() as u64).to_le_bytes());
        f.extend(datos);
        f
    }

    /// DFF sin comprimir o, con `dst`, comprimido con el codificador de prueba.
    pub(crate) fn dff(frecuencia: u32, canales: &[Vec<u8>], dst: bool) -> Vec<u8> {
        let nc = canales.len();
        let n = canales[0].len();
        let mut inter = Vec::with_capacity(n * nc);
        for i in 0..n {
            for c in canales {
                inter.push(c[i]);
            }
        }
        let trozo = |id: &[u8], cuerpo: &[u8]| {
            let mut v = id.to_vec();
            v.extend((cuerpo.len() as u64).to_be_bytes());
            v.extend_from_slice(cuerpo);
            if cuerpo.len() % 2 == 1 {
                v.push(0);
            }
            v
        };
        let mut prop = b"SND ".to_vec();
        prop.extend(trozo(b"FS  ", &frecuencia.to_be_bytes()));
        let mut chnl = (nc as u16).to_be_bytes().to_vec();
        for c in 0..nc {
            chnl.extend(format!("C{c:03}").as_bytes());
        }
        prop.extend(trozo(b"CHNL", &chnl));
        prop.extend(trozo(b"CMPR", if dst { b"DST \x00" } else { b"DSD \x00" }));
        let mut cuerpo = b"DSD ".to_vec();
        cuerpo.extend(trozo(b"FVER", &0x0105_0000u32.to_be_bytes()));
        cuerpo.extend(trozo(b"PROP", &prop));
        if dst {
            let bt = (frecuencia / 75 / 8) as usize;
            let tramas = n.div_ceil(bt);
            let mut d = Vec::new();
            let mut frte = (tramas as u32).to_be_bytes().to_vec();
            frte.extend(75u16.to_be_bytes());
            d.extend(trozo(b"FRTE", &frte));
            for t in 0..tramas {
                let mut tr = inter[t * bt * nc..((t + 1) * bt * nc).min(inter.len())].to_vec();
                tr.resize(bt * nc, SILENCIO);
                d.extend(trozo(b"DSTF", &crate::audio::dst::pruebas::codificar(&tr, nc, 32)));
            }
            cuerpo.extend(trozo(b"DST ", &d));
        } else {
            cuerpo.extend(trozo(b"DSD ", &inter));
        }
        trozo(b"FRM8", &cuerpo)
    }

    fn seno(n: usize, f: f64, fs: f64, a: f64) -> Vec<f64> {
        (0..n).map(|i| a * (2.0 * std::f64::consts::PI * f * i as f64 / fs).sin()).collect()
    }

    fn temporal(nombre: &str, datos: &[u8]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hifi-dsd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let r = d.join(nombre);
        std::fs::write(&r, datos).unwrap();
        r
    }

    fn todo(d: &mut DecodificadorDsd) -> Vec<f64> {
        let mut v = Vec::new();
        while let Some(b) = d.siguiente().unwrap() {
            match b {
                Bloque::Flotante(x) => v.extend(x),
                Bloque::Entero(x) => v.extend(x.iter().map(|&m| m as f64)),
            }
        }
        v
    }

    #[test]
    fn cabecera_dsf() {
        let c = vec![vec![SILENCIO; 5000], vec![SILENCIO; 5000]];
        let f = dsf(2_822_400, &c, true);
        let info = leer_info(&mut io::Cursor::new(f)).unwrap();
        assert_eq!(info.frecuencia, 2_822_400);
        assert_eq!(info.canales, 2);
        assert_eq!(info.muestras, 40_000);
        assert!(info.lsb_primero);
        assert_eq!(info.nombre(), "DSD64");
    }

    #[test]
    fn tablas_coinciden_con_fir_directo() {
        let d = Diseno::nuevo(2_822_400, 176_400);
        let h1 = &d.h1;
        assert_eq!(h1.len(), d.tablas.len() * 8);
        let b = 0b1011_0010u8;
        let k = 3;
        let directo: f64 = (0..8).map(|p| if b >> p & 1 == 1 { h1[8 * k + p] } else { -h1[8 * k + p] }).sum();
        assert!((d.tablas[k][b as usize] - directo).abs() < 1e-15);
    }

    #[test]
    fn silencio_da_cero() {
        let d = diseno(2_822_400, 176_400);
        let mut c = Conversor::new(d, 1);
        let entrada = vec![vec![SILENCIO; 80_000]];
        let mut s = Vec::new();
        c.procesar(&entrada, 80_000, &mut s);
        let max = s[2000..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(max < 1e-7, "silencio de DSD: {max}");
    }

    /// Un seno de −6 dB SACD (0.25 de modulación... = −12 dBFS tras +6 dB)
    /// sale con su amplitud, a 176.4 kHz, y alineado en el tiempo (el
    /// retardo de los filtros está compensado).
    #[test]
    fn seno_a_pcm_con_amplitud_y_fase() {
        let fs = 2_822_400.0;
        let x = seno(2_822_400 / 2, 1000.0, fs, 0.25);
        let bits = modular(&x);
        let f = dsf(2_822_400, &[bits.clone(), bits], false);
        let r = temporal("seno.dsf", &f);
        let mut d = DecodificadorDsd::abrir(&r).unwrap();
        assert_eq!(d.origen().frecuencia, 176_400);
        assert_eq!(d.origen().dsd, Some(2_822_400));
        let v = todo(&mut d);
        let l: Vec<f64> = v.iter().step_by(2).copied().collect();
        assert_eq!(l.len(), 88_200);
        // Amplitud y retardo medidos (proyección sobre seno y coseno, que
        // promedia el ruido del modulador de prueba): ×2 (+6 dB) y 1,5 bits
        // de retardo (1 del modulador de prueba, ½ del FIR de longitud par).
        let (mut a_s, mut a_c) = (0.0, 0.0);
        for (i, v) in l[5000..80_000].iter().enumerate() {
            let w = 2.0 * std::f64::consts::PI * 1000.0 * (i + 5000) as f64 / 176_400.0;
            a_s += v * w.sin();
            a_c += v * w.cos();
        }
        let amplitud = (a_s * a_s + a_c * a_c).sqrt() / 37_500.0;
        let retardo_bits = -(a_c / a_s).atan() / (2.0 * std::f64::consts::PI * 1000.0 / 2_822_400.0);
        assert!((amplitud - 0.5).abs() < 1e-3, "amplitud {amplitud}");
        assert!((retardo_bits - 1.5).abs() < 0.2, "retardo {retardo_bits} bits");
    }

    /// Buscar da exactamente las mismas muestras que llegar decodificando.
    #[test]
    fn busqueda_exacta_pcm_y_dop() {
        let x = seno(600_000, 3000.0, 2_822_400.0, 0.3);
        let bits = modular(&x);
        for (nombre, datos) in [
            ("b.dsf", dsf(2_822_400, &[bits.clone(), bits.clone()], true)),
            ("b.dff", dff(2_822_400, &[bits.clone(), bits.clone()], false)),
            ("bdst.dff", dff(2_822_400, &[bits.clone(), bits.clone()], true)),
        ] {
            let r = temporal(nombre, &datos);
            let mut d = DecodificadorDsd::abrir(&r).unwrap();
            let todo_pcm = todo(&mut d);
            let s = d.buscar(0.1).unwrap();
            let desde = (s * 176_400.0).round() as usize * 2;
            let resto = todo(&mut d);
            assert_eq!(resto.len(), todo_pcm.len() - desde, "{nombre}");
            let dif = resto.iter().zip(&todo_pcm[desde..]).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(dif < 1e-12, "{nombre}: {dif}");
            // DoP: los bytes tal cual, 2 por palabra.
            assert!(d.a_dop());
            assert_eq!(d.origen().frecuencia, 176_400);
            let palabras = todo(&mut d);
            let w = palabras[2] as i64 as u32;
            assert_eq!(w >> 24, 0);
            assert_eq!((w >> 16 & 0xFF) as u8, bits[2]);
            assert_eq!((w >> 8 & 0xFF) as u8, bits[3]);
            d.buscar(0.05).unwrap();
            let p2 = todo(&mut d);
            assert_eq!(&p2[..], &palabras[8820 * 2..], "{nombre} DoP");
        }
    }

    #[test]
    fn pista_de_iso() {
        let tramas = sacd::pruebas::tramas_prueba(6, 2);
        let iso = sacd::pruebas::iso(&tramas, 2, &[2, 4], true);
        let r = temporal("disco.iso", &iso);
        let pista = sacd::ruta_virtual(&r, 2);
        assert!(es_dsd(&pista));
        let mut d = DecodificadorDsd::abrir(&pista).unwrap();
        assert!((d.duracion() - 4.0 / 75.0).abs() < 1e-9);
        assert!(d.a_dop());
        let v = todo(&mut d);
        assert_eq!(v.len(), 4 * 4704 / 2 * 2);
        let w = v[0] as i64 as u32;
        assert_eq!((w >> 16 & 0xFF) as u8, tramas[2][0]);
        assert_eq!((w >> 8 & 0xFF) as u8, tramas[2][2]);
    }

    #[test]
    fn marcadores_dop_alternan_entre_bloques() {
        let mut v = [0x0012_3400i32; 6];
        let mut fa = true;
        sellar_dop(&mut v[..4], 2, &mut fa);
        sellar_dop(&mut v[4..], 2, &mut fa);
        let m: Vec<u32> = v.iter().map(|&w| w as u32 >> 24).collect();
        assert_eq!(m, vec![0x05, 0x05, 0xFA, 0xFA, 0x05, 0x05]);
        assert!(v.iter().all(|&w| w as u32 & 0xFFFF00 == 0x123400));
    }

    #[test]
    fn multicanal_se_mezcla_sin_pasar_de_la_escala() {
        let m = mezcla_estereo(6).unwrap();
        let peor: f64 = m.iter().map(|[a, _]| a.abs()).sum();
        assert!(peor <= 1.0 + 1e-12);
    }
}
