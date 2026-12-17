//! Imágenes ISO de SACD (Scarlet Book): el disco, sus pistas con título e
//! intérprete, y la lectura del audio de una pista (DSD sin comprimir o
//! comprimido con DST, `dst.rs`).
//!
//! Disposición (sectores de 2048 bytes, todo en big-endian):
//!
//! - Sector 510: TOC maestra (`SACDMTOC`): dónde están las TOC de las áreas
//!   estéreo y multicanal. Sector 511: textos del álbum (`SACDText`).
//! - TOC de área (`TWOCHTOC` / `MULCHTOC`): canales, formato de trama (DST o
//!   DSD «3 en 14»/«3 en 16»), número de pistas; la siguen la lista de
//!   pistas por sector (`SACDTRL1`), por tiempo (`SACDTRL2`) y los textos de
//!   las pistas (`SACDTTxt`).
//! - Sectores de audio: una cabecera de 1 byte (número de paquetes y de
//!   comienzos de trama, si es DST), la información de cada paquete
//!   (comienzo de trama, tipo, longitud) y de cada trama que empieza (su
//!   código de tiempo m:s:f, 75 tramas por segundo), y luego los paquetes.
//!   Los de audio, uno tras otro, forman las tramas: 1/75 s de DSD64
//!   intercalado por bytes (4704 bytes por canal) o una trama DST.
//!
//! En la biblioteca cada pista es una ruta virtual `disco.iso#N` (N desde
//! 1): ver `ruta_virtual`. Así la portada de la carpeta, el análisis de picos
//! y las listas funcionan igual que con un archivo por pista.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::dst::Dst;

pub const SECTOR: u64 = 2048;
const TOC_MAESTRA: u64 = 510;
/// Tramas por segundo.
pub const TRAMAS_SEG: u32 = 75;
/// Bytes de DSD64 por canal en una trama.
pub const BYTES_TRAMA: usize = 4704;
pub const FRECUENCIA: u32 = 2_822_400;
const SEGUNDOS_POR_MINUTO: u32 = 60;
/// Caracteres de control (por debajo del espacio): en los textos, espacios.
const PRIMER_IMPRIMIBLE: u32 = 0x20;
/// Canales como máximo (5.1).
const MAX_CANALES: u16 = 6;

// Disposición de la TOC (Scarlet Book). Cada bloque empieza con una firma
// de 8 letras.
const FIRMA: usize = 8;
/// TOC maestra: dos sectores (el segundo, los textos del disco).
const SECTORES_TOC_MAESTRA: usize = 2;
const MTOC_AREA_ESTEREO: usize = 64;
const MTOC_AREA_MULTICANAL: usize = 72;
const MTOC_ANIO: usize = 120;
/// Un año anterior a este es que no lo tiene.
const ANIO_MIN: u16 = 1900;
/// Textos del disco: punteros al álbum y al artista, y a su otra versión
/// (si las primeras están vacías).
const MTEXT_ALBUM: usize = 16;
const MTEXT_ARTISTA: usize = 18;
const MTEXT_ALBUM_OTRO: usize = 32;
const MTEXT_ARTISTA_OTRO: usize = 34;
/// TOC del área: sectores que ocupa (como mucho 96), frecuencia, formato
/// de trama, canales, número de pistas y primer y último sector de audio.
const AREA_SECTORES: usize = 10;
const AREA_SECTORES_MAX: usize = 96;
const AREA_FRECUENCIA: usize = 20;
const AREA_FORMATO: usize = 21;
const AREA_CANALES: usize = 32;
const AREA_PISTAS: usize = 69;
const AREA_INICIO: usize = 72;
const AREA_FIN: usize = 76;
/// Código de frecuencia de DSD64 (64·44,1 kHz), la única de los SACD.
const CODIGO_DSD64: u8 = 4;
/// Formato de trama: DST, o sin comprimir (dos variantes).
const MASCARA_FORMATO: u8 = 0x0F;
const FORMATO_DST: u8 = 0;
const FORMATO_PLANO_1: u8 = 2;
const FORMATO_PLANO_2: u8 = 3;
/// Textos de las pistas: tras la firma, un puntero de 16 bits por pista; en
/// cada una, el número de textos y, 4 bytes después, cada texto con su tipo
/// delante (2 bytes).
const TEXTOS_CABECERA: usize = 4;
const TEXTO_CABECERA: usize = 2;
const TEXTO_TITULO: u8 = 0x01;
const TEXTO_INTERPRETE: u8 = 0x02;
const TEXTO_COMPOSITOR: u8 = 0x04;
/// Sectores de los bloques que se saltan.
const SECTORES_IGL: usize = 2;
const SECTORES_ACC: usize = 32;
/// Lista de pistas: tras la firma, 255 entradas de 32 bits con el comienzo
/// y luego 255 con la longitud (en sectores o en código de tiempo m:s:f).
const PISTAS_TOC: usize = 255;
const ENTRADA_PISTA: usize = std::mem::size_of::<u32>();

// Sectores de audio: un byte de cabecera (paquetes en los 3 bits altos,
// tramas que empiezan en los 3 siguientes y DST en el bajo), 2 bytes por
// paquete y el código de tiempo de cada trama que empieza (4 bytes con
// DST, 3 sin).
const PAQUETES_MAX: usize = 7;
const INFO_PAQUETE: usize = 2;
const TIEMPO_CON_DST: usize = 4;
const TIEMPO_SIN_DST: usize = 3;
const DESPLAZA_PAQUETES: u32 = 5;
const DESPLAZA_TRAMAS: u32 = 2;
const MASCARA_3_BITS: u8 = 0b111;
/// Tipo de paquete con audio.
const PAQUETE_AUDIO: u8 = 2;
/// Paquete: comienzo de trama (bit alto), tipo (3 bits) y largo (11 bits).
const DESPLAZA_COMIENZO: u32 = 7;
const DESPLAZA_TIPO: u32 = 3;
/// Margen de la búsqueda alrededor de la lista de pistas (las tramas
/// cruzan sectores).
const MARGEN_SECTORES: u32 = 16;

fn error(texto: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, texto.into())
}

fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Código de tiempo m:s:f a número de trama.
fn trama_de(m: u8, s: u8, f: u8) -> u32 {
    (m as u32 * SEGUNDOS_POR_MINUTO + s as u32) * TRAMAS_SEG + f as u32
}

/// Ruta de la pista `n` (desde 1) de un ISO: `disco.iso#n`.
pub fn ruta_virtual(iso: &Path, n: usize) -> PathBuf {
    let mut s = iso.as_os_str().to_owned();
    s.push(format!("#{n}"));
    PathBuf::from(s)
}

/// Si la ruta es una pista de un ISO: (ruta del ISO, número de pista desde 1).
pub fn pista_de(ruta: &Path) -> Option<(PathBuf, usize)> {
    let s = ruta.to_str()?;
    let (iso, n) = s.rsplit_once('#')?;
    if !iso.to_ascii_lowercase().ends_with(".iso") {
        return None;
    }
    let n: usize = n.parse().ok().filter(|&n| n >= 1)?;
    Some((PathBuf::from(iso), n))
}

/// El archivo de verdad detrás de una ruta (el ISO en una pista virtual).
pub fn archivo_real(ruta: &Path) -> PathBuf {
    pista_de(ruta).map(|(iso, _)| iso).unwrap_or_else(|| ruta.to_path_buf())
}

/// Texto de los TOC: hasta el primer 0, en el juego de caracteres del disco
/// (ISO 646/8859-1; si es UTF-8 válido, como UTF-8). Los de Japón/Corea/
/// China (Shift-JIS, etc.) salen con los caracteres latinos que tengan.
fn texto(b: &[u8], desde: usize) -> String {
    let Some(r) = b.get(desde..) else { return String::new() };
    let fin = r.iter().position(|&c| c == 0).unwrap_or(r.len());
    let r = &r[..fin];
    let s = match std::str::from_utf8(r) {
        Ok(s) => s.to_string(),
        Err(_) => r.iter().map(|&c| c as char).collect(),
    };
    s.chars().map(|c| if (c as u32) < PRIMER_IMPRIMIBLE { ' ' } else { c }).collect::<String>().trim().to_string()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pista {
    pub numero: usize,
    pub titulo: String,
    pub interprete: String,
    pub compositor: String,
    /// Sector donde empieza y número de sectores.
    pub inicio_lsn: u32,
    pub largo_lsn: u32,
    /// Primera trama (desde el comienzo del área) y número de tramas.
    pub inicio: u32,
    pub tramas: u32,
}

impl Pista {
    pub fn duracion(&self) -> f64 {
        self.tramas as f64 / TRAMAS_SEG as f64
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Disco {
    pub album: String,
    pub artista: String,
    pub anio: Option<u16>,
    pub canales: u16,
    pub dst: bool,
    pub inicio_lsn: u32,
    pub fin_lsn: u32,
    /// Área multicanal (se usa si no hay estéreo).
    pub multicanal: bool,
    pub pistas: Vec<Pista>,
}

fn leer_sectores(f: &mut (impl Read + Seek), lsn: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut v = vec![0u8; n * SECTOR as usize];
    f.seek(SeekFrom::Start(lsn * SECTOR))?;
    f.read_exact(&mut v)?;
    Ok(v)
}

/// Lee la TOC del disco y la del área estéreo (o la multicanal si no hay).
pub fn leer_disco(f: &mut (impl Read + Seek)) -> io::Result<Disco> {
    let m = leer_sectores(f, TOC_MAESTRA, SECTORES_TOC_MAESTRA)?;
    if &m[..FIRMA] != b"SACDMTOC" {
        return Err(error("No es una imagen de SACD (falta la TOC maestra)"));
    }
    let estereo = be32(&m, MTOC_AREA_ESTEREO);
    let multicanal = be32(&m, MTOC_AREA_MULTICANAL);
    let anio = Some(be16(&m, MTOC_ANIO)).filter(|&a| a > ANIO_MIN);
    let mut d = Disco { anio, ..Default::default() };
    let t = &m[SECTOR as usize..];
    if &t[..FIRMA] == b"SACDText" {
        let pos = |i: usize| be16(t, i) as usize;
        d.album = if pos(MTEXT_ALBUM) > 0 { texto(t, pos(MTEXT_ALBUM)) } else { String::new() };
        d.artista = if pos(MTEXT_ARTISTA) > 0 { texto(t, pos(MTEXT_ARTISTA)) } else { String::new() };
        if d.album.is_empty() && pos(MTEXT_ALBUM_OTRO) > 0 {
            d.album = texto(t, pos(MTEXT_ALBUM_OTRO));
        }
        if d.artista.is_empty() && pos(MTEXT_ARTISTA_OTRO) > 0 {
            d.artista = texto(t, pos(MTEXT_ARTISTA_OTRO));
        }
    }
    let (lsn, mc) = match (estereo, multicanal) {
        (e, _) if e > 0 => (e, false),
        (_, m) if m > 0 => (m, true),
        _ => return Err(error("El SACD no tiene áreas de audio")),
    };
    d.multicanal = mc;
    leer_area(f, lsn as u64, &mut d)?;
    Ok(d)
}

fn leer_area(f: &mut (impl Read + Seek), lsn: u64, d: &mut Disco) -> io::Result<()> {
    let a = leer_sectores(f, lsn, 1)?;
    if &a[..FIRMA] != b"TWOCHTOC" && &a[..FIRMA] != b"MULCHTOC" {
        return Err(error("TOC de área no válida"));
    }
    let tam = (be16(&a, AREA_SECTORES) as usize).clamp(1, AREA_SECTORES_MAX);
    let toc = leer_sectores(f, lsn, tam)?;
    if a[AREA_FRECUENCIA] != CODIGO_DSD64 {
        return Err(error(format!("Frecuencia de SACD no soportada (código {})", a[AREA_FRECUENCIA])));
    }
    d.dst = match a[AREA_FORMATO] & MASCARA_FORMATO {
        FORMATO_DST => true,
        FORMATO_PLANO_1 | FORMATO_PLANO_2 => false,
        x => return Err(error(format!("Formato de trama de SACD desconocido ({x})"))),
    };
    d.canales = a[AREA_CANALES] as u16;
    if !(1..=MAX_CANALES).contains(&d.canales) {
        return Err(error(format!("SACD con {} canales", d.canales)));
    }
    let n = a[AREA_PISTAS] as usize;
    d.inicio_lsn = be32(&a, AREA_INICIO);
    d.fin_lsn = be32(&a, AREA_FIN);
    let mut pistas: Vec<Pista> = (1..=n).map(|numero| Pista { numero, ..Default::default() }).collect();
    let mut textos_leidos = false;
    let mut p = SECTOR as usize;
    while p + FIRMA <= toc.len() {
        let s = &toc[p..];
        match &s[..FIRMA] {
            b"SACDTTxt" => {
                if !textos_leidos {
                    for (i, pista) in pistas.iter_mut().enumerate() {
                        let pos = be16(s, FIRMA + std::mem::size_of::<u16>() * i) as usize;
                        if pos == 0 || pos >= s.len() {
                            continue;
                        }
                        let cuantos = s[pos];
                        let mut q = pos + TEXTOS_CABECERA;
                        for j in 0..cuantos {
                            if q + TEXTO_CABECERA >= s.len() {
                                break;
                            }
                            let tipo = s[q];
                            q += TEXTO_CABECERA;
                            let v = texto(s, q);
                            match tipo {
                                TEXTO_TITULO => pista.titulo = v,
                                TEXTO_INTERPRETE => pista.interprete = v,
                                TEXTO_COMPOSITOR => pista.compositor = v,
                                _ => {}
                            }
                            if j + 1 < cuantos {
                                while q < s.len() && s[q] != 0 {
                                    q += 1;
                                }
                                while q < s.len() && s[q] == 0 {
                                    q += 1;
                                }
                            }
                        }
                    }
                    textos_leidos = true;
                }
                p += SECTOR as usize;
            }
            b"SACD_IGL" => p += SECTORES_IGL * SECTOR as usize,
            b"SACD_ACC" => p += SECTORES_ACC * SECTOR as usize,
            b"SACDTRL1" => {
                for (i, pista) in pistas.iter_mut().enumerate() {
                    pista.inicio_lsn = be32(s, FIRMA + ENTRADA_PISTA * i);
                    pista.largo_lsn = be32(s, FIRMA + ENTRADA_PISTA * PISTAS_TOC + ENTRADA_PISTA * i);
                }
                p += SECTOR as usize;
            }
            b"SACDTRL2" => {
                for (i, pista) in pistas.iter_mut().enumerate() {
                    let t = FIRMA + ENTRADA_PISTA * i;
                    let l = FIRMA + ENTRADA_PISTA * PISTAS_TOC + ENTRADA_PISTA * i;
                    pista.inicio = trama_de(s[t], s[t + 1], s[t + 2]);
                    pista.tramas = trama_de(s[l], s[l + 1], s[l + 2]);
                }
                p += SECTOR as usize;
            }
            _ => break,
        }
    }
    if pistas.iter().all(|p| p.tramas == 0) {
        return Err(error("SACD sin lista de pistas"));
    }
    for p in &mut pistas {
        if p.titulo.is_empty() {
            p.titulo = format!("Pista {}", p.numero);
        }
    }
    d.pistas = pistas;
    Ok(())
}

/// Lee el disco de un archivo ISO.
pub fn disco(iso: &Path) -> io::Result<Disco> {
    let mut f = File::open(iso)?;
    leer_disco(&mut f)
}

/// Lector del audio de una pista: entrega tramas de DSD intercalado por
/// bytes (MSB primero), ya sin comprimir.
pub struct LectorPista<F: Read + Seek> {
    archivo: F,
    pub disco: Disco,
    pub pista: Pista,
    dst: Option<Dst>,
    /// Siguiente sector que se va a leer.
    lsn: u32,
    sector: Vec<u8>,
    /// Trama que se está juntando: (número, datos), y las ya completas.
    juntando: Option<(u32, Vec<u8>)>,
    listas: std::collections::VecDeque<(u32, Vec<u8>)>,
    /// Siguiente trama que se entrega (absoluta, desde el comienzo del área).
    siguiente: u32,
    pub errores_dst: u64,
}

impl<F: Read + Seek> LectorPista<F> {
    pub fn new(mut archivo: F, numero: usize) -> io::Result<Self> {
        let disco = leer_disco(&mut archivo)?;
        let pista = disco
            .pistas
            .iter()
            .find(|p| p.numero == numero)
            .cloned()
            .ok_or_else(|| error(format!("El SACD no tiene pista {numero}")))?;
        let dst = if disco.dst { Some(Dst::new(disco.canales as usize, BYTES_TRAMA).map_err(error)?) } else { None };
        let mut l = LectorPista {
            archivo,
            disco,
            pista,
            dst,
            lsn: 0,
            sector: vec![0; SECTOR as usize],
            juntando: None,
            listas: Default::default(),
            siguiente: 0,
            errores_dst: 0,
        };
        l.ir_a(0)?;
        Ok(l)
    }

    pub fn canales(&self) -> u16 {
        self.disco.canales
    }

    /// Tramas de la pista.
    pub fn tramas(&self) -> u32 {
        self.pista.tramas
    }

    /// Primera trama de cada sector (si en él empieza alguna).
    fn primera_trama(&mut self, lsn: u32) -> io::Result<Option<u32>> {
        self.archivo.seek(SeekFrom::Start(lsn as u64 * SECTOR))?;
        let mut cab = [0u8; 1 + INFO_PAQUETE * PAQUETES_MAX + TIEMPO_CON_DST];
        self.archivo.read_exact(&mut cab)?;
        let paquetes = (cab[0] >> DESPLAZA_PAQUETES) as usize;
        let tramas = (cab[0] >> DESPLAZA_TRAMAS & MASCARA_3_BITS) as usize;
        if tramas == 0 || paquetes > PAQUETES_MAX {
            return Ok(None);
        }
        let i = 1 + INFO_PAQUETE * paquetes;
        Ok(Some(trama_de(cab[i], cab[i + 1], cab[i + 2])))
    }

    /// Se coloca para entregar la trama `k` de la pista (desde 0).
    pub fn ir_a(&mut self, k: u32) -> io::Result<()> {
        let k = k.min(self.pista.tramas);
        let objetivo = self.pista.inicio + k;
        // Búsqueda binaria del último sector que empieza una trama ≤ objetivo.
        let (mut lo, mut hi) = (self.disco.inicio_lsn, self.disco.fin_lsn.max(self.disco.inicio_lsn));
        // Acotada con la lista de pistas (con margen: las tramas cruzan sectores).
        if self.pista.inicio_lsn >= lo && self.pista.inicio_lsn <= hi {
            lo = self.pista.inicio_lsn.saturating_sub(MARGEN_SECTORES).max(self.disco.inicio_lsn);
            hi = (self.pista.inicio_lsn + self.pista.largo_lsn + MARGEN_SECTORES).min(hi);
        }
        let mut mejor = lo;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            // Sectores sin comienzo de trama: el siguiente que tenga.
            let mut s = mid;
            let mut t = None;
            while s < hi && t.is_none() {
                t = self.primera_trama(s)?;
                if t.is_none() {
                    s += 1;
                }
            }
            match t {
                Some(t) if t <= objetivo => {
                    mejor = s;
                    lo = s + 1;
                }
                _ => hi = mid,
            }
        }
        self.lsn = mejor;
        self.juntando = None;
        self.listas.clear();
        self.siguiente = objetivo;
        Ok(())
    }

    /// Lee un sector y junta sus paquetes de audio en tramas.
    fn leer_sector(&mut self) -> io::Result<bool> {
        if self.lsn > self.disco.fin_lsn {
            return Ok(false);
        }
        self.archivo.seek(SeekFrom::Start(self.lsn as u64 * SECTOR))?;
        let mut hecho = 0;
        while hecho < self.sector.len() {
            match self.archivo.read(&mut self.sector[hecho..])? {
                0 => break,
                n => hecho += n,
            }
        }
        if hecho < self.sector.len() {
            return Ok(false);
        }
        self.lsn += 1;
        let s = &self.sector;
        let paquetes = (s[0] >> DESPLAZA_PAQUETES) as usize;
        let n_tramas = (s[0] >> DESPLAZA_TRAMAS & MASCARA_3_BITS) as usize;
        let dst = s[0] & 1 == 1;
        let mut q = 1;
        let mut info = Vec::with_capacity(paquetes);
        for _ in 0..paquetes {
            let comienzo = s[q] >> DESPLAZA_COMIENZO == 1;
            let tipo = s[q] >> DESPLAZA_TIPO & MASCARA_3_BITS;
            let largo = ((s[q] as usize & MASCARA_3_BITS as usize) << u8::BITS) | s[q + 1] as usize;
            info.push((comienzo, tipo, largo));
            q += INFO_PAQUETE;
        }
        let mut tiempos = Vec::with_capacity(n_tramas);
        for _ in 0..n_tramas {
            tiempos.push(trama_de(s[q], s[q + 1], s[q + 2]));
            q += if dst { TIEMPO_CON_DST } else { TIEMPO_SIN_DST };
        }
        let mut t = 0;
        for (comienzo, tipo, largo) in info {
            if q + largo > s.len() {
                break;
            }
            if tipo == PAQUETE_AUDIO {
                if comienzo {
                    if let Some(j) = self.juntando.take() {
                        self.listas.push_back(j);
                    }
                    if let Some(&n) = tiempos.get(t) {
                        self.juntando = Some((n, Vec::with_capacity(BYTES_TRAMA * self.disco.canales as usize)));
                    }
                    t += 1;
                }
                if let Some((_, v)) = &mut self.juntando {
                    v.extend_from_slice(&s[q..q + largo]);
                }
            }
            q += largo;
        }
        Ok(true)
    }

    /// Siguiente trama de la pista, ya en DSD (intercalado por bytes).
    /// `None` al final de la pista.
    pub fn trama(&mut self, salida: &mut Vec<u8>) -> io::Result<Option<()>> {
        let fin = self.pista.inicio + self.pista.tramas;
        let total = BYTES_TRAMA * self.disco.canales as usize;
        while self.siguiente < fin {
            // La trama que toca: o ya está junta, o hay que leer más.
            while let Some((n, datos)) = self.listas.pop_front() {
                if n < self.siguiente {
                    continue;
                }
                if n > self.siguiente {
                    // Falta una trama (sector ilegible): silencio en su lugar.
                    self.listas.push_front((n, datos));
                    salida.clear();
                    salida.resize(total, super::dsd::SILENCIO);
                    self.siguiente += 1;
                    return Ok(Some(()));
                }
                self.siguiente += 1;
                match &mut self.dst {
                    Some(d) => {
                        if d.decodificar(&datos, salida).is_err() {
                            self.errores_dst += 1;
                        }
                    }
                    None => {
                        salida.clear();
                        salida.extend_from_slice(&datos[..datos.len().min(total)]);
                        salida.resize(total, super::dsd::SILENCIO);
                    }
                }
                return Ok(Some(()));
            }
            if !self.leer_sector()? {
                // Final del área: la trama a medias, si la hay, y luego silencio.
                if let Some(j) = self.juntando.take() {
                    self.listas.push_back(j);
                    continue;
                }
                salida.clear();
                salida.resize(total, super::dsd::SILENCIO);
                self.siguiente += 1;
                return Ok(Some(()));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
pub(crate) mod pruebas {
    //! Un ISO de SACD sintético (con la disposición de arriba) para probar
    //! el lector; también lo usan las pruebas de `dsd.rs` y la biblioteca.
    use super::*;

    fn poner16(v: &mut [u8], i: usize, x: u16) {
        v[i..i + 2].copy_from_slice(&x.to_be_bytes());
    }
    fn poner32(v: &mut [u8], i: usize, x: u32) {
        v[i..i + 4].copy_from_slice(&x.to_be_bytes());
    }
    fn tc(n: u32) -> [u8; 3] {
        [(n / 75 / 60) as u8, (n / 75 % 60) as u8, (n % 75) as u8]
    }

    /// Construye un ISO con las tramas dadas (DSD intercalado, una por
    /// elemento) repartidas en pistas de `por_pista` tramas. Con `dst`, cada
    /// trama se comprime con el codificador de prueba.
    pub fn iso(tramas: &[Vec<u8>], canales: u16, por_pista: &[u32], dst: bool) -> Vec<u8> {
        let s = SECTOR as usize;
        let area = 540u32;
        let toc_sectores = 4u16;
        let inicio_audio = area + toc_sectores as u32;
        // Audio: paquetes de hasta 2045 bytes, varios por sector.
        let mut sectores: Vec<Vec<u8>> = Vec::new();
        let mut comienzos_lsn = Vec::new();
        let cuerpos: Vec<Vec<u8>> = tramas
            .iter()
            .map(|t| if dst { crate::audio::dst::pruebas::codificar(t, canales as usize, 16) } else { t.clone() })
            .collect();
        let mut pendiente: Vec<(u32, bool, Vec<u8>)> = Vec::new(); // (trama, comienzo, trozo)
        for (n, c) in cuerpos.iter().enumerate() {
            for (i, trozo) in c.chunks(1500).enumerate() {
                pendiente.push((n as u32, i == 0, trozo.to_vec()));
            }
        }
        let mut i = 0;
        while i < pendiente.len() {
            let mut sector = vec![0u8; s];
            let mut paquetes = Vec::new();
            let mut tiempos = Vec::new();
            let mut ocupado = 1usize;
            while i < pendiente.len() && paquetes.len() < 7 {
                let (n, comienzo, trozo) = &pendiente[i];
                let extra = 2 + if *comienzo { if dst { 4 } else { 3 } } else { 0 };
                if ocupado + extra + trozo.len() > s {
                    break;
                }
                ocupado += extra + trozo.len();
                if *comienzo {
                    tiempos.push(*n);
                    comienzos_lsn.push((*n, inicio_audio + sectores.len() as u32));
                }
                paquetes.push((*comienzo, trozo.clone()));
                i += 1;
            }
            sector[0] = (paquetes.len() as u8) << 5 | (tiempos.len() as u8) << 2 | dst as u8;
            let mut q = 1;
            for (c, t) in &paquetes {
                sector[q] = (*c as u8) << 7 | 2 << 3 | (t.len() >> 8) as u8;
                sector[q + 1] = t.len() as u8;
                q += 2;
            }
            for &n in &tiempos {
                sector[q..q + 3].copy_from_slice(&tc(n));
                q += if dst { 4 } else { 3 };
            }
            for (_, t) in &paquetes {
                sector[q..q + t.len()].copy_from_slice(t);
                q += t.len();
            }
            sectores.push(sector);
        }
        let fin = inicio_audio + sectores.len() as u32 - 1;
        let total = (inicio_audio as usize + sectores.len()) * s;
        let mut v = vec![0u8; total];
        // TOC maestra y textos.
        let m = TOC_MAESTRA as usize * s;
        v[m..m + 8].copy_from_slice(b"SACDMTOC");
        v[m + 8] = 1;
        v[m + 9] = 20;
        poner32(&mut v, m + 64, area);
        poner16(&mut v, m + 84, toc_sectores);
        poner16(&mut v, m + 120, 2004);
        let t = m + s;
        v[t..t + 8].copy_from_slice(b"SACDText");
        poner16(&mut v, t + 16, 64);
        poner16(&mut v, t + 18, 96);
        v[t + 64..t + 64 + 13].copy_from_slice(b"Album de prue");
        v[t + 96..t + 96 + 7].copy_from_slice(b"Artista");
        // TOC del área.
        let a = area as usize * s;
        v[a..a + 8].copy_from_slice(b"TWOCHTOC");
        v[a + 8] = 1;
        v[a + 9] = 20;
        poner16(&mut v, a + 10, toc_sectores);
        v[a + 20] = 4;
        v[a + 21] = if dst { 0 } else { 2 };
        v[a + 32] = canales as u8;
        v[a + 69] = por_pista.len() as u8;
        poner32(&mut v, a + 72, inicio_audio);
        poner32(&mut v, a + 76, fin);
        let mut acumulado = 0u32;
        let trl1 = a + s;
        v[trl1..trl1 + 8].copy_from_slice(b"SACDTRL1");
        let trl2 = a + 2 * s;
        v[trl2..trl2 + 8].copy_from_slice(b"SACDTRL2");
        let txt = a + 3 * s;
        v[txt..txt + 8].copy_from_slice(b"SACDTTxt");
        let mut pos_txt = 8 + 2 * por_pista.len() + 8;
        for (k, &n) in por_pista.iter().enumerate() {
            let lsn = comienzos_lsn.iter().find(|(t, _)| *t == acumulado).map_or(inicio_audio, |x| x.1);
            poner32(&mut v, trl1 + 8 + 4 * k, lsn);
            poner32(&mut v, trl1 + 8 + 4 * 255 + 4 * k, 10);
            v[trl2 + 8 + 4 * k..trl2 + 8 + 4 * k + 3].copy_from_slice(&tc(acumulado));
            v[trl2 + 8 + 4 * 255 + 4 * k..trl2 + 8 + 4 * 255 + 4 * k + 3].copy_from_slice(&tc(n));
            acumulado += n;
            // Texto: 1 elemento (título).
            poner16(&mut v, txt + 8 + 2 * k, pos_txt as u16);
            let p = txt + pos_txt;
            v[p] = 1;
            v[p + 4] = 0x01;
            v[p + 5] = 0x20;
            let titulo = format!("Titulo {}", k + 1);
            v[p + 6..p + 6 + titulo.len()].copy_from_slice(titulo.as_bytes());
            pos_txt += 6 + titulo.len() + 2;
        }
        for (k, sec) in sectores.iter().enumerate() {
            let o = (inicio_audio as usize + k) * s;
            v[o..o + s].copy_from_slice(sec);
        }
        v
    }

    pub fn tramas_prueba(n: usize, canales: usize) -> Vec<Vec<u8>> {
        (0..n)
            .map(|k| {
                (0..BYTES_TRAMA * canales)
                    .map(|i| ((i as u32).wrapping_mul(2654435761).wrapping_add(k as u32 * 977) >> 24) as u8)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn lee_toc_y_textos() {
        let v = iso(&tramas_prueba(5, 2), 2, &[2, 3], false);
        let d = leer_disco(&mut io::Cursor::new(&v)).unwrap();
        assert_eq!(d.album, "Album de prue");
        assert_eq!(d.artista, "Artista");
        assert_eq!(d.anio, Some(2004));
        assert_eq!(d.canales, 2);
        assert!(!d.dst);
        assert_eq!(d.pistas.len(), 2);
        assert_eq!(d.pistas[1].titulo, "Titulo 2");
        assert_eq!((d.pistas[1].inicio, d.pistas[1].tramas), (2, 3));
    }

    #[test]
    fn tramas_de_cada_pista_y_busqueda() {
        for dst in [false, true] {
            let tramas = tramas_prueba(7, 2);
            let v = iso(&tramas, 2, &[3, 4], dst);
            let mut l = LectorPista::new(io::Cursor::new(v.clone()), 2).unwrap();
            let mut t = Vec::new();
            for k in 0..4 {
                assert!(l.trama(&mut t).unwrap().is_some());
                assert!(t == tramas[3 + k], "dst {dst} trama {k}");
            }
            assert!(l.trama(&mut t).unwrap().is_none());
            l.ir_a(2).unwrap();
            l.trama(&mut t).unwrap();
            assert!(t == tramas[5], "búsqueda (dst {dst})");
            let mut l1 = LectorPista::new(io::Cursor::new(v), 1).unwrap();
            l1.ir_a(1).unwrap();
            l1.trama(&mut t).unwrap();
            assert!(t == tramas[1]);
            assert_eq!(l1.errores_dst, 0);
        }
    }

    #[test]
    fn rutas_virtuales() {
        let r = ruta_virtual(Path::new("/m/Disco.ISO"), 3);
        assert_eq!(r, PathBuf::from("/m/Disco.ISO#3"));
        assert_eq!(pista_de(&r), Some((PathBuf::from("/m/Disco.ISO"), 3)));
        assert_eq!(pista_de(Path::new("/m/a#3.flac")), None);
        assert_eq!(pista_de(Path::new("/m/a.iso#0")), None);
        assert_eq!(archivo_real(&r), PathBuf::from("/m/Disco.ISO"));
    }
}
