//! Lector propio de WAV con PCM entero o flotante (`WAVE_FORMAT_PCM`,
//! `WAVE_FORMAT_IEEE_FLOAT` y `WAVE_FORMAT_EXTENSIBLE` con esos subtipos).
//!
//! Symphonia lee bien los WAV correctos, pero no abre:
//! - RF64 / BW64 (WAV de más de 4 GB: grabaciones largas en alta
//!   resolución; 32 bits a 384 kHz llegan a 4 GB en 46 minutos);
//! - archivos con la cabecera sin terminar de escribir (tamaño 0 de una
//!   grabación cortada) o con el RIFF más largo que el archivo (descarga
//!   truncada);
//! - un bloque `fmt ` de PCM de tamaño no estándar (20 bytes, etc.);
//!
//! En los WAV escritos «en flujo» (tamaño 0xFFFFFFFF) da una duración de
//! horas.
//!
//! Este lector se queda solo con lo que importa (formato y posición de los
//! datos) y es tolerante con los tamaños: si el del bloque `data` no es
//! creíble, los datos llegan hasta el final del archivo. Las muestras se
//! entregan exactamente igual que con Symphonia: enteros alineados a la
//! izquierda con los bits de relleno en cero (bit-perfect), o `f64` sin
//! recortar. Los demás códecs dentro de WAV (ADPCM, A-law, μ-law) siguen
//! yendo por Symphonia.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::formato::{leer_pcm, mascara_bits, Bloque, Origen, TipoFuente};

/// Frames por bloque entregado.
const FRAMES_POR_BLOQUE: usize = 4096;
const MAX_FMT_BYTES: u64 = 64;

/// Cabecera RIFF ("RIFF", tamaño, "WAVE"), identificador de contenedor y
/// cabecera de cada bloque (identificador y tamaño).
const CABECERA_RIFF: usize = 12;
const ID: usize = 4;
const CABECERA_BLOQUE: usize = 8;
/// Bloque `ds64` de RF64: tamaños de 64 bits; el de los datos, en su byte 8.
const DS64_LARGO: usize = 24;
const DS64_DATOS: usize = 8;
/// Tamaño de 32 bits que remite al bloque `ds64`.
const TAM_EN_DS64: u64 = u32::MAX as u64;

/// Bloque `fmt `: largo mínimo y posición de cada campo.
const FMT_MIN: u64 = 16;
const FMT_ETIQUETA: usize = 0;
const FMT_CANALES: usize = 2;
const FMT_FRECUENCIA: usize = 4;
const FMT_BLOQUE: usize = 12;
const FMT_BITS: usize = 14;
/// `WAVE_FORMAT_EXTENSIBLE`: bits válidos y GUID del subtipo, y largo del
/// bloque que los trae.
const FMT_VALIDOS: usize = 18;
const FMT_GUID: usize = 24;
const FMT_EXTENSIBLE: usize = 40;
/// GUID de subtipo: la etiqueta en sus 2 primeros bytes, dos ceros y el
/// sufijo común.
const GUID_CEROS: std::ops::Range<usize> = 2..4;
const GUID_SUFIJO: usize = 4;

/// Etiquetas de formato.
const FORMATO_PCM: u16 = 1;
const FORMATO_FLOTANTE: u16 = 3;
const FORMATO_EXTENSIBLE: u16 = 0xFFFE;
/// Bytes por muestra entera que se leen.
const BYTES_ENTERO_MAX: u8 = 4;
/// Bytes de las muestras flotantes.
const BYTES_F32: u8 = size_of::<f32>() as u8;
const BYTES_F64: u8 = size_of::<f64>() as u8;
/// Sufijo común de los GUID de subtipo de `WAVE_FORMAT_EXTENSIBLE`
/// (`xxxxxxxx-0000-0010-8000-00aa00389b71`).
const SUFIJO_GUID: [u8; 12] = [0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];

struct FormatoWav {
    etiqueta: u16,
    canales: u16,
    frecuencia: u32,
    bloque: u16,
    bits: u16,
    ext: Option<(u16, u16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Muestra {
    /// Entero con signo (sin signo si ocupa 1 byte) de `bytes` bytes, con
    /// `validos` bits significativos (los de arriba).
    Entero { bytes: u8, validos: u8 },
    /// IEEE 754 de 4 u 8 bytes.
    Flotante { bytes: u8 },
}

/// Lo que dice la cabecera.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub frecuencia: u32,
    pub canales: u16,
    pub muestra: Muestra,
    /// Bytes por frame.
    pub bloque: u16,
    /// Posición del primer byte de audio.
    pub inicio: u64,
    /// Bytes de audio; `None` = hasta el final del flujo (tamaño
    /// desconocido mientras se descarga).
    pub largo: Option<u64>,
    /// "RIFF", "RF64" o "BW64".
    pub contenedor: &'static str,
    /// Se corrigió un tamaño de la cabecera que no cuadraba con el archivo.
    pub corregido: bool,
}

impl Info {
    pub fn frames(&self) -> Option<u64> {
        self.largo.map(|l| l / self.bloque as u64)
    }

    pub fn origen(&self) -> Origen {
        let (tipo, codec) = match self.muestra {
            Muestra::Entero { validos, .. } => (TipoFuente::Entera { bits: validos as u32 }, "PCM"),
            Muestra::Flotante { .. } => (TipoFuente::Flotante { con_perdida: false }, "PCM flotante"),
        };
        Origen { frecuencia: self.frecuencia, canales: self.canales, tipo, codec: codec.into(), ..Default::default() }
    }
}

fn error(texto: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, texto.into())
}

fn u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

/// Lee la cabecera. `Ok(None)`: es un WAV, pero con un códec que no es PCM
/// (se deja a Symphonia). `largo_archivo`: tamaño total conocido.
pub fn leer_info<R: Read + Seek>(r: &mut R, largo_archivo: Option<u64>) -> io::Result<Option<Info>> {
    r.seek(SeekFrom::Start(0))?;
    let mut cab = [0u8; CABECERA_RIFF];
    r.read_exact(&mut cab)?;
    let contenedor = match &cab[..ID] {
        b"RIFF" => "RIFF",
        b"RF64" => "RF64",
        b"BW64" => "BW64",
        _ => return Err(error("No es un archivo WAV")),
    };
    if &cab[CABECERA_BLOQUE..CABECERA_RIFF] != b"WAVE" {
        return Err(error("RIFF que no es WAVE"));
    }
    let mut pos = CABECERA_RIFF as u64;
    let mut ds64_data: Option<u64> = None;
    let mut formato = None;
    loop {
        r.seek(SeekFrom::Start(pos))?;
        let mut c = [0u8; CABECERA_BLOQUE];
        if r.read_exact(&mut c).is_err() {
            return Err(error("WAV sin bloque de datos"));
        }
        let tam = u32_le(&c[ID..]) as u64;
        let cuerpo = pos + CABECERA_BLOQUE as u64;
        match &c[..ID] {
            b"ds64" => {
                let mut d = [0u8; DS64_LARGO];
                r.read_exact(&mut d)?;
                ds64_data = Some(u64_le(&d[DS64_DATOS..]));
            }
            b"fmt " => {
                if tam < FMT_MIN {
                    return Err(error("Bloque fmt demasiado corto"));
                }
                let mut f = vec![0u8; tam.min(MAX_FMT_BYTES) as usize];
                r.read_exact(&mut f)?;
                let etiqueta = u16_le(&f[FMT_ETIQUETA..]);
                let canales = u16_le(&f[FMT_CANALES..]);
                let frecuencia = u32_le(&f[FMT_FRECUENCIA..]);
                let bloque = u16_le(&f[FMT_BLOQUE..]);
                let bits = u16_le(&f[FMT_BITS..]);
                // WAVE_FORMAT_EXTENSIBLE: bits válidos y subtipo.
                let ext = if etiqueta == FORMATO_EXTENSIBLE && f.len() >= FMT_EXTENSIBLE {
                    let validos = u16_le(&f[FMT_VALIDOS..]);
                    let guid = &f[FMT_GUID..FMT_EXTENSIBLE];
                    if guid[GUID_SUFIJO..] == SUFIJO_GUID && guid[GUID_CEROS] == [0, 0] {
                        Some((u16_le(guid), validos))
                    } else {
                        // Subtipo raro (Ambisonics...): a Symphonia.
                        Some((0, validos))
                    }
                } else {
                    None
                };
                formato = Some(FormatoWav { etiqueta, canales, frecuencia, bloque, bits, ext });
            }
            b"data" => {
                let FormatoWav { etiqueta, canales, frecuencia, bloque, bits, ext } =
                    formato.ok_or_else(|| error("WAV con los datos antes del formato"))?;
                let tipo = match ext {
                    Some((sub, _)) => sub,
                    None => etiqueta,
                };
                if canales == 0 || frecuencia == 0 || bloque == 0 || bloque % canales != 0 {
                    return Err(error("Cabecera de WAV no válida"));
                }
                let bytes = (bloque / canales) as u8;
                let muestra = match tipo {
                    FORMATO_PCM if (1..=BYTES_ENTERO_MAX).contains(&bytes) => {
                        let maximo = bytes as u16 * u8::BITS as u16;
                        let validos = match ext {
                            Some((_, v)) if v > 0 && v <= maximo => v,
                            _ if bits > 0 && bits <= maximo => bits,
                            _ => maximo,
                        };
                        Muestra::Entero { bytes, validos: validos as u8 }
                    }
                    FORMATO_FLOTANTE if bytes == BYTES_F32 || bytes == BYTES_F64 => Muestra::Flotante { bytes },
                    FORMATO_PCM | FORMATO_FLOTANTE => return Err(error(format!("WAV con muestras de {bytes} bytes no soportado"))),
                    _ => return Ok(None),
                };
                let mut corregido = false;
                let declarado = if tam == TAM_EN_DS64 { ds64_data } else { Some(tam) };
                let disponible = largo_archivo.map(|l| l.saturating_sub(cuerpo));
                let largo = match (declarado, disponible) {
                    // Cabecera sin terminar (grabación cortada).
                    (Some(0), d) => {
                        corregido = d.is_some();
                        d
                    }
                    (Some(n), Some(d)) if n > d => {
                        corregido = true;
                        Some(d)
                    }
                    (Some(n), _) => Some(n),
                    // Escrito en flujo: hasta el final.
                    (None, d) => d,
                };
                let largo = largo.map(|l| l / bloque as u64 * bloque as u64);
                return Ok(Some(Info { frecuencia, canales, muestra, bloque, inicio: cuerpo, largo, contenedor, corregido }));
            }
            _ => {}
        }
        // Siguiente bloque (alineado a 2 bytes).
        let siguiente = cuerpo + tam + (tam & 1);
        if largo_archivo.is_some_and(|l| siguiente >= l) {
            return Err(error("WAV sin bloque de datos"));
        }
        pos = siguiente;
    }
}

/// Cabecera de un WAV en disco (para la biblioteca).
pub fn info_de(ruta: &Path) -> Option<Info> {
    let mut f = File::open(ruta).ok()?;
    let largo = f.metadata().ok().map(|m| m.len());
    leer_info(&mut f, largo).ok().flatten()
}

pub struct DecodificadorWav {
    archivo: File,
    info: Info,
    /// Frame siguiente.
    pos: u64,
    crudo: Vec<u8>,
}

impl DecodificadorWav {
    /// `Ok(None)`: WAV con un códec que no es PCM (lo abre Symphonia).
    pub fn abrir(ruta: &Path) -> Result<Option<Self>, String> {
        let mut archivo = File::open(ruta).map_err(|e| format!("No se puede abrir {}: {e}", ruta.display()))?;
        let largo = archivo.metadata().ok().map(|m| m.len());
        let info = match leer_info(&mut archivo, largo) {
            Ok(Some(i)) => i,
            Ok(None) => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", ruta.display())),
        };
        archivo.seek(SeekFrom::Start(info.inicio)).map_err(|e| e.to_string())?;
        Ok(Some(DecodificadorWav { archivo, info, pos: 0, crudo: Vec::new() }))
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn duracion(&self) -> Option<f64> {
        self.info.frames().map(|f| f as f64 / self.info.frecuencia as f64)
    }

    /// Busca con precisión de muestra. Devuelve la posición en segundos.
    pub fn buscar(&mut self, segundos: f64) -> Result<f64, String> {
        let fs = self.info.frecuencia as f64;
        let mut frame = (segundos.max(0.0) * fs).round() as u64;
        if let Some(n) = self.info.frames() {
            frame = frame.min(n);
        }
        let byte = frame
            .checked_mul(u64::from(self.info.bloque))
            .and_then(|desplazamiento| self.info.inicio.checked_add(desplazamiento))
            .ok_or("Posición fuera del rango del archivo WAV")?;
        self.archivo.seek(SeekFrom::Start(byte)).map_err(|e| format!("No se pudo buscar: {e}"))?;
        self.pos = frame;
        Ok(frame as f64 / fs)
    }

    /// Siguiente bloque intercalado, o `None` al final.
    pub fn siguiente(&mut self) -> Result<Option<Bloque>, String> {
        let bloque = self.info.bloque as usize;
        let mut frames = FRAMES_POR_BLOQUE as u64;
        if let Some(n) = self.info.frames() {
            frames = frames.min(n.saturating_sub(self.pos));
        }
        if frames == 0 {
            return Ok(None);
        }
        self.crudo.resize(frames as usize * bloque, 0);
        let mut hecho = 0;
        while hecho < self.crudo.len() {
            match self.archivo.read(&mut self.crudo[hecho..]) {
                Ok(0) => break,
                Ok(n) => hecho += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("Error leyendo el archivo: {e}")),
            }
        }
        // Al final del archivo solo cuentan los frames completos.
        let leidos = hecho / bloque;
        if leidos == 0 {
            return Ok(None);
        }
        let datos = &self.crudo[..leidos * bloque];
        self.pos += leidos as u64;
        Ok(Some(convertir(datos, self.info.muestra)))
    }
}

/// Bytes de muestras → bloque (enteros alineados a la izquierda con el
/// relleno en cero, o flotantes sin recortar).
pub fn convertir(datos: &[u8], muestra: Muestra) -> Bloque {
    match muestra {
        Muestra::Entero { bytes, validos } => {
            let mascara = mascara_bits(validos as u32);
            let mut v = leer_pcm(datos, bytes as usize);
            v.iter_mut().for_each(|x| *x &= mascara);
            Bloque::Entero(v)
        }
        Muestra::Flotante { bytes: BYTES_F32 } => {
            Bloque::Flotante(datos.chunks_exact(BYTES_F32 as usize).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64).collect())
        }
        Muestra::Flotante { .. } => {
            Bloque::Flotante(datos.chunks_exact(BYTES_F64 as usize).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect())
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::io::Cursor;

    fn wav(contenedor: &[u8], tam_data: u32, fmt: &[u8], datos: &[u8], ds64: Option<u64>) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend(contenedor);
        v.extend(0u32.to_le_bytes());
        v.extend(b"WAVE");
        if let Some(d) = ds64 {
            v.extend(b"ds64");
            v.extend(28u32.to_le_bytes());
            v.extend(0u64.to_le_bytes());
            v.extend(d.to_le_bytes());
            v.extend(0u64.to_le_bytes());
            v.extend(0u32.to_le_bytes());
        }
        v.extend(b"fmt ");
        v.extend((fmt.len() as u32).to_le_bytes());
        v.extend(fmt);
        v.extend(b"data");
        v.extend(tam_data.to_le_bytes());
        v.extend(datos);
        v
    }

    fn fmt_pcm(canales: u16, bits: u16) -> Vec<u8> {
        let b = canales * bits / 8;
        let mut f = Vec::new();
        f.extend(1u16.to_le_bytes());
        f.extend(canales.to_le_bytes());
        f.extend(44_100u32.to_le_bytes());
        f.extend((44_100 * b as u32).to_le_bytes());
        f.extend(b.to_le_bytes());
        f.extend(bits.to_le_bytes());
        f
    }

    #[test]
    fn rf64_usa_ds64() {
        let datos = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let w = wav(b"RF64", 0xFFFF_FFFF, &fmt_pcm(2, 24), &datos, Some(12));
        let largo = w.len() as u64;
        let i = leer_info(&mut Cursor::new(w), Some(largo)).unwrap().unwrap();
        assert_eq!(i.contenedor, "RF64");
        assert_eq!(i.frames(), Some(2));
        assert!(!i.corregido);
    }

    #[test]
    fn tamano_cero_hasta_el_final() {
        let datos = [0u8; 40];
        let w = wav(b"RIFF", 0, &fmt_pcm(2, 16), &datos, None);
        let largo = w.len() as u64;
        let i = leer_info(&mut Cursor::new(w), Some(largo)).unwrap().unwrap();
        assert_eq!(i.frames(), Some(10));
        assert!(i.corregido);
    }

    #[test]
    fn flujo_sin_tamano_conocido() {
        let w = wav(b"RIFF", 0xFFFF_FFFF, &fmt_pcm(2, 16), &[0u8; 8], None);
        let i = leer_info(&mut Cursor::new(w), None).unwrap().unwrap();
        assert_eq!(i.largo, None);
    }

    #[test]
    fn enteros_alineados_y_relleno_en_cero() {
        // 20 bits en 24: los 4 bits bajos (y los 8 de alineación) a cero
        // aunque el archivo traiga basura.
        let b = convertir(&[0xFF, 0xFF, 0x7F], Muestra::Entero { bytes: 3, validos: 20 });
        let Bloque::Entero(v) = b else { panic!() };
        assert_eq!(v[0], 0x7FFF_F000);
        let b = convertir(&[0x00, 0xFF], Muestra::Entero { bytes: 1, validos: 8 });
        let Bloque::Entero(v) = b else { panic!() };
        assert_eq!(v, vec![i32::MIN, 0x7F00_0000]);
    }

    #[test]
    fn otros_codecs_a_symphonia() {
        let mut f = fmt_pcm(2, 16);
        f[0] = 6; // A-law
        let w = wav(b"RIFF", 4, &f, &[0u8; 4], None);
        let largo = w.len() as u64;
        assert_eq!(leer_info(&mut Cursor::new(w), Some(largo)).unwrap(), None);
    }
}
