//! Decodificación con Symphonia.
//!
//! - Fuentes sin pérdida: enteros `i32` alineados a la izquierda, sin
//!   conversión (§3.1).
//! - Fuentes con pérdida: `f64` sin recortar los picos > 0 dBFS (§3.2). Los
//!   decodificadores de MP3 y Vorbis de Symphonia recortan por dentro a ±1.0;
//!   se usan copias sin ese recorte (`src-tauri/vendor/`, `[patch.crates-io]`).
//! - WAV con PCM entero o flotante: lector propio (`wav.rs`), que además
//!   abre RF64/BW64 y WAV con la cabecera rota o truncada.
//! - Gapless activado y búsqueda con precisión de muestra (§3.3). En MP4/M4A
//!   el retardo y el relleno del codificador (lista de ediciones `elst` o
//!   `iTunSMPB`), que Symphonia no aplica, se recortan aquí
//!   (`retardo_mp4.rs`). En Ogg Opus, igual con el `pre-skip` y la posición
//!   de la última página (`opus.rs`).
//! - Opus: Symphonia lee el Ogg y `opus.rs` decodifica los paquetes.
//! - Monkey's Audio (APE): lector propio aparte (`ape.rs`).
//! - DSD (DSF, DFF, pistas de ISO de SACD): lector propio (`dsd.rs`), a PCM
//!   de 64 bits o, si el motor lo pide (`a_dop`), en palabras DoP intactas.

use std::fs::File;
use std::path::{Path, PathBuf};

use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{self, CodecType, Decoder, DecoderOptions, VerificationCheck};
use symphonia::core::errors::Error as ErrorSym;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

use super::ape::DecApe;
use super::dsd::DecodificadorDsd;
use super::formato::{Bloque, Origen, TipoFuente, BITS_S16, BITS_S32, CANALES_POR_DEFECTO};
use super::opus::{self, DecOpus};
use super::retardo_mp4::{self, Recorte};
use super::wav::DecodificadorWav;

/// Frames que se decodifican antes del punto buscado en una pista MP4 con
/// recorte, y se tiran: el AAC solapa cada paquete con el anterior, y el
/// primero que sale después de reiniciar el decodificador no está completo.
const PREROLL_MP4: u64 = 2048;
/// Paquetes dañados seguidos que se saltan antes de dar la pista por rota.
const MAX_ERRORES_SEGUIDOS: usize = 64;
/// Bits de una fuente sin pérdida que no los dice, y los que se aceptan.
const BITS_FUENTE_POR_DEFECTO: u32 = BITS_S16;
const BITS_FUENTE_MIN: u32 = u8::BITS;
const BITS_FUENTE_MAX: u32 = BITS_S32;

/// El decodificador de los paquetes: los de Symphonia, o el de Opus.
enum Paquetes {
    Sym(Box<dyn Decoder>),
    Opus(Box<DecOpus>),
}

impl Paquetes {
    fn reset(&mut self) {
        match self {
            Paquetes::Sym(d) => d.reset(),
            Paquetes::Opus(d) => d.reiniciar(),
        }
    }
}

struct DecSym {
    ruta: PathBuf,
    lector: Box<dyn FormatReader>,
    decodificador: Paquetes,
    /// Frames que se decodifican y se tiran antes del punto buscado, con recorte.
    preroll: u64,
    pista: u32,
    origen: Origen,
    /// Duración en frames, si el contenedor la indica.
    frames_totales: Option<u64>,
    buf_entero: Option<SampleBuffer<i32>>,
    buf_flotante: Option<SampleBuffer<f64>>,
    /// Frames a descartar después de una búsqueda.
    descartar: u64,
    /// Se buscó el final exacto de la pista (o más allá): no queda nada
    /// que entregar.
    agotado: bool,
    base: Option<TimeBase>,
    /// MD5 del audio sin comprimir que guarda el archivo (STREAMINFO de FLAC).
    md5: Option<[u8; crate::audio::verificacion::BYTES_MD5]>,
    /// Retardo y relleno del codificador en MP4 (gapless).
    recorte: Option<Recorte>,
    /// Con recorte: primer frame de la pista (en frames del contenedor,
    /// contando el retardo) que se entrega. Sube tras una búsqueda.
    desde: u64,
    /// Con recorte: frame del contenedor donde acaba el audio de verdad.
    fin: Option<u64>,
}

fn nombre_codec(c: CodecType) -> &'static str {
    match c {
        codecs::CODEC_TYPE_FLAC => "FLAC",
        codecs::CODEC_TYPE_ALAC => "ALAC",
        codecs::CODEC_TYPE_WAVPACK => "WavPack",
        codecs::CODEC_TYPE_MP3 => "MP3",
        codecs::CODEC_TYPE_MP2 => "MP2",
        codecs::CODEC_TYPE_MP1 => "MP1",
        codecs::CODEC_TYPE_AAC => "AAC",
        codecs::CODEC_TYPE_VORBIS => "Vorbis",
        codecs::CODEC_TYPE_OPUS => "Opus",
        codecs::CODEC_TYPE_PCM_F32LE
        | codecs::CODEC_TYPE_PCM_F32BE
        | codecs::CODEC_TYPE_PCM_F64LE
        | codecs::CODEC_TYPE_PCM_F64BE => "PCM flotante",
        _ => "PCM",
    }
}

fn es_pcm_entero(c: CodecType) -> bool {
    use codecs::*;
    [
        CODEC_TYPE_PCM_S8, CODEC_TYPE_PCM_U8,
        CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S16BE, CODEC_TYPE_PCM_U16LE, CODEC_TYPE_PCM_U16BE,
        CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S24BE, CODEC_TYPE_PCM_U24LE, CODEC_TYPE_PCM_U24BE,
        CODEC_TYPE_PCM_S32LE, CODEC_TYPE_PCM_S32BE, CODEC_TYPE_PCM_U32LE, CODEC_TYPE_PCM_U32BE,
    ]
    .contains(&c)
}

fn es_pcm_flotante(c: CodecType) -> bool {
    use codecs::*;
    [CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_F32BE, CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_F64BE].contains(&c)
}

impl DecSym {
    fn abrir(ruta: &Path) -> Result<Self, String> {
        // Ogg Opus: el recorte gapless se hace aquí (`opus.rs`), no en Symphonia.
        let lector = match Self::sondear(ruta, true)? {
            l if l.tracks().iter().any(|t| t.codec_params.codec == codecs::CODEC_TYPE_OPUS) => Self::sondear(ruta, false)?,
            l => l,
        };
        let pista = lector
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != codecs::CODEC_TYPE_NULL)
            .ok_or("El archivo no tiene pistas de audio")?;
        let p = &pista.codec_params;
        let frecuencia = p.sample_rate.ok_or("Frecuencia de muestreo desconocida")?;
        let canales = p.channels.map(|c| c.count() as u16).unwrap_or(CANALES_POR_DEFECTO);
        if frecuencia == 0 || canales == 0 {
            return Err("La frecuencia de muestreo y los canales deben ser positivos".into());
        }
        let codec = p.codec;
        let sin_perdida = matches!(codec, codecs::CODEC_TYPE_FLAC | codecs::CODEC_TYPE_ALAC | codecs::CODEC_TYPE_WAVPACK)
            || es_pcm_entero(codec);
        let tipo = if sin_perdida {
            let bits = p.bits_per_sample.unwrap_or(BITS_FUENTE_POR_DEFECTO).clamp(BITS_FUENTE_MIN, BITS_FUENTE_MAX);
            TipoFuente::Entera { bits }
        } else {
            TipoFuente::Flotante { con_perdida: !es_pcm_flotante(codec) }
        };
        // MP4/M4A: el retardo y el relleno del codificador (Symphonia no
        // los aplica). Devuelve `None` enseguida si no es un MP4.
        let es_opus = codec == codecs::CODEC_TYPE_OPUS;
        let recorte = if es_opus { opus::recorte(ruta) } else { retardo_mp4::leer(ruta, frecuencia) };
        let frames_totales = match recorte {
            Some(Recorte { validos: Some(v), .. }) => Some(v),
            Some(r) => p.n_frames.map(|n| n.saturating_sub(r.retardo)),
            None => p.n_frames,
        };
        let base = p.time_base;
        let md5 = match p.verification_check {
            // Todo ceros = el codificador no lo calculó.
            Some(VerificationCheck::Md5(m)) if m.iter().any(|&b| b != 0) => Some(m),
            _ => None,
        };
        let id = pista.id;
        let decodificador = if es_opus {
            let cabecera = p.extra_data.as_deref().ok_or("Opus sin cabecera OpusHead")?;
            Paquetes::Opus(Box::new(DecOpus::nuevo(cabecera)?))
        } else {
            Paquetes::Sym(
                symphonia::default::get_codecs()
                    .make(p, &DecoderOptions::default())
                    .map_err(|e| format!("Códec no soportado: {e}"))?,
            )
        };

        Ok(DecSym {
            ruta: ruta.to_path_buf(),
            lector,
            decodificador,
            preroll: if es_opus { opus::PREROLL } else { PREROLL_MP4 },
            pista: id,
            origen: Origen { frecuencia, canales, tipo, codec: nombre_codec(codec).into(), ..Default::default() },
            frames_totales,
            buf_entero: None,
            buf_flotante: None,
            descartar: 0,
            agotado: false,
            base,
            md5,
            recorte,
            desde: recorte.map_or(0, |r| r.retardo),
            fin: recorte.and_then(|r| r.validos.map(|v| r.retardo.saturating_add(v))),
        })
    }

    fn sondear(ruta: &Path, gapless: bool) -> Result<Box<dyn FormatReader>, String> {
        let archivo = File::open(ruta).map_err(|e| format!("No se puede abrir {}: {e}", ruta.display()))?;
        let mss = MediaSourceStream::new(Box::new(archivo), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = ruta.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let opciones = FormatOptions { enable_gapless: gapless, ..Default::default() };
        symphonia::default::get_probe()
            .format(&hint, mss, &opciones, &MetadataOptions::default())
            .map(|s| s.format)
            .map_err(|e| format!("Formato no reconocido ({}): {e}", ruta.display()))
    }

    /// Retardo y relleno del codificador que se recortan (MP4), si los hay.
    fn recorte(&self) -> Option<Recorte> {
        self.recorte
    }

    fn origen(&self) -> &Origen {
        &self.origen
    }

    fn ruta(&self) -> &Path {
        &self.ruta
    }

    /// MD5 del PCM original según el archivo, si lo trae (FLAC).
    fn md5_audio(&self) -> Option<[u8; crate::audio::verificacion::BYTES_MD5]> {
        self.md5
    }

    fn duracion(&self) -> Option<f64> {
        self.frames_totales.map(|f| f as f64 / self.origen.frecuencia as f64)
    }

    /// Siguiente bloque intercalado, o `None` al final de la pista.
    fn siguiente(&mut self) -> Result<Option<Bloque>, String> {
        if self.agotado {
            return Ok(None);
        }
        let mut errores = 0;
        loop {
            if errores >= MAX_ERRORES_SEGUIDOS {
                return Err("Demasiados paquetes de audio dañados consecutivos".into());
            }
            let paquete = match self.lector.next_packet() {
                Ok(p) => p,
                Err(ErrorSym::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(ErrorSym::ResetRequired) => {
                    self.decodificador.reset();
                    errores += 1;
                    continue;
                }
                Err(e) => return Err(format!("Error leyendo el archivo: {e}")),
            };
            if paquete.track_id() != self.pista {
                continue;
            }
            let inicio = self.ts_a_frames(paquete.ts());
            if self.fin.is_some_and(|f| inicio >= f) {
                // Solo queda relleno del codificador.
                return Ok(None);
            }
            let mut bloque = match &mut self.decodificador {
                Paquetes::Sym(d) => {
                    let decodificado = match d.decode(&paquete) {
                        Ok(d) => d,
                        // Un paquete corrupto no detiene la reproducción.
                        Err(ErrorSym::DecodeError(_)) => {
                            errores += 1;
                            continue;
                        }
                        Err(e) => return Err(format!("Error decodificando: {e}")),
                    };
                    if decodificado.frames() == 0 {
                        continue;
                    }
                    copiar(self.origen.es_entera(), &mut self.buf_entero, &mut self.buf_flotante, decodificado)
                }
                Paquetes::Opus(d) => match d.decodificar(paquete.buf(), paquete.dur()) {
                    Some(m) if !m.is_empty() => Bloque::Flotante(m),
                    // Paquete dañado o vacío: se salta, como en los demás.
                    _ => {
                        errores += 1;
                        continue;
                    }
                },
            };
            errores = 0;
            if self.recorte.is_some() {
                // Gapless MP4: solo lo que cae en [desde, fin).
                let c = self.origen.canales;
                let n = bloque.frames(c) as u64;
                if let Some(f) = self.fin {
                    if inicio + n > f {
                        bloque.conservar_inicio((f - inicio) as usize, c);
                    }
                }
                if inicio < self.desde {
                    bloque.descartar_inicio((self.desde - inicio).min(n) as usize, c);
                }
                if bloque.muestras() == 0 {
                    continue;
                }
                return Ok(Some(bloque));
            }
            if self.descartar > 0 {
                let frames = bloque.frames(self.origen.canales) as u64;
                let quitar = self.descartar.min(frames);
                bloque.descartar_inicio(quitar as usize, self.origen.canales);
                self.descartar -= quitar;
                if bloque.muestras() == 0 {
                    continue;
                }
            }
            return Ok(Some(bloque));
        }
    }

    /// Busca con precisión de muestra. Devuelve la posición en segundos.
    fn buscar(&mut self, segundos: f64) -> Result<f64, String> {
        let segundos = segundos.max(0.0);
        if let Some(r) = self.recorte {
            return self.buscar_con_recorte(r, segundos);
        }
        // El final exacto (o más allá) no es un error: la pista acaba ahí y
        // se sigue con la siguiente. Symphonia lo rechaza («end of stream»
        // en FLAC y MP3, «out-of-range» pasado el final).
        let objetivo = (segundos * self.origen.frecuencia as f64) as u64;
        if let Some(total) = self.frames_totales.filter(|&t| objetivo >= t) {
            self.agotado = true;
            return Ok(total as f64 / self.origen.frecuencia as f64);
        }
        self.agotado = false;
        let tiempo = Time::new(segundos.trunc() as u64, segundos.fract());
        match self.lector.seek(SeekMode::Accurate, SeekTo::Time { time: tiempo, track_id: Some(self.pista) }) {
            Ok(buscado) => {
                self.decodificador.reset();
                let requerido = self.ts_a_frames(buscado.required_ts);
                self.descartar = requerido.saturating_sub(self.ts_a_frames(buscado.actual_ts));
                Ok(requerido as f64 / self.origen.frecuencia as f64)
            }
            Err(e) => self.buscar_decodificando(objetivo).map_err(|_| format!("No se pudo buscar: {e}")),
        }
    }

    /// Si el contenedor no sabe buscar en este archivo, se reabre y se llega
    /// decodificando desde el principio (tirando lo de antes): más lento,
    /// pero suena en el punto pedido en vez de volver al principio.
    fn buscar_decodificando(&mut self, objetivo: u64) -> Result<f64, String> {
        let mut nuevo = DecSym::abrir(&self.ruta)?;
        nuevo.descartar = objetivo;
        *self = nuevo;
        Ok(objetivo as f64 / self.origen.frecuencia as f64)
    }

    /// Búsqueda en un MP4 (u Ogg Opus) con recorte: el instante 0 de la pista es el frame
    /// `retardo` del contenedor. Se empieza a decodificar `preroll`
    /// frames antes y se tiran, para que el primer frame entregado salga
    /// igual que si se hubiera llegado decodificando desde el principio.
    fn buscar_con_recorte(&mut self, r: Recorte, segundos: f64) -> Result<f64, String> {
        let fs = self.origen.frecuencia as u64;
        let mut objetivo = r.retardo.saturating_add((segundos * fs as f64).round() as u64);
        if let Some(f) = self.fin {
            objetivo = objetivo.min(f);
        }
        let previo = objetivo.saturating_sub(self.preroll);
        let ts = self.frames_a_ts(previo);
        self.lector
            .seek(SeekMode::Accurate, SeekTo::TimeStamp { ts, track_id: self.pista })
            .map_err(|e| format!("No se pudo buscar: {e}"))?;
        self.decodificador.reset();
        self.descartar = 0;
        self.desde = objetivo.max(r.retardo);
        Ok((self.desde - r.retardo) as f64 / fs as f64)
    }

    fn frames_a_ts(&self, frames: u64) -> u64 {
        match self.base {
            Some(tb) => (frames as u128 * tb.denom as u128 / (tb.numer as u128 * self.origen.frecuencia as u128).max(1)) as u64,
            None => frames,
        }
    }

    fn ts_a_frames(&self, ts: u64) -> u64 {
        match self.base {
            Some(tb) => (ts as u128 * tb.numer as u128 * self.origen.frecuencia as u128 / tb.denom as u128) as u64,
            None => ts,
        }
    }
}


/// Decodificador de una pista: el lector propio de WAV PCM (`wav.rs`) o
/// Symphonia para todo lo demás.
pub struct Decodificador {
    interno: Interno,
}

enum Interno {
    Sym(Box<DecSym>),
    Wav { dec: Box<DecodificadorWav>, ruta: PathBuf, origen: Origen },
    Ape { dec: Box<DecApe>, ruta: PathBuf },
    Dsd { dec: Box<DecodificadorDsd>, ruta: PathBuf },
}

/// ¿Puede ser un WAV (por la extensión)?
fn es_wav(ruta: &Path) -> bool {
    matches!(
        ruta.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("wav") | Some("wave") | Some("rf64") | Some("bwf")
    )
}

impl Decodificador {
    pub fn abrir(ruta: &Path) -> Result<Self, String> {
        if super::dsd::es_dsd(ruta) {
            let dec = DecodificadorDsd::abrir(ruta)?;
            return Ok(Decodificador { interno: Interno::Dsd { dec: Box::new(dec), ruta: ruta.to_path_buf() } });
        }
        if es_wav(ruta) {
            // WAV con PCM: lector propio. Otro códec dentro de WAV, o un
            // archivo que no es WAV aunque lo diga la extensión: Symphonia.
            match DecodificadorWav::abrir(ruta) {
                Ok(Some(dec)) => {
                    let origen = dec.info().origen();
                    return Ok(Decodificador { interno: Interno::Wav { dec: Box::new(dec), ruta: ruta.to_path_buf(), origen } });
                }
                Ok(None) => {}
                Err(e) => {
                    if let Ok(d) = DecSym::abrir(ruta) {
                        return Ok(Decodificador { interno: Interno::Sym(Box::new(d)) });
                    }
                    return Err(e);
                }
            }
        }
        if ruta.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ape")) {
            let dec = DecApe::abrir(ruta)?;
            return Ok(Decodificador { interno: Interno::Ape { dec: Box::new(dec), ruta: ruta.to_path_buf() } });
        }
        Ok(Decodificador { interno: Interno::Sym(Box::new(DecSym::abrir(ruta)?)) })
    }

    /// Retardo y relleno del codificador que se recortan (MP4), si los hay.
    pub fn recorte(&self) -> Option<Recorte> {
        match &self.interno {
            Interno::Sym(d) => d.recorte(),
            Interno::Wav { .. } | Interno::Ape { .. } | Interno::Dsd { .. } => None,
        }
    }

    /// DSD: pasa a entregar el DSD intacto en palabras DoP (sin marcador,
    /// lo pone el motor), desde el principio. `false` si no es DSD o no se
    /// puede (más de dos canales).
    pub fn a_dop(&mut self) -> bool {
        match &mut self.interno {
            Interno::Dsd { dec, .. } => dec.a_dop(),
            _ => false,
        }
    }

    /// DSD que se puede mandar intacto por DoP (mono o estéreo).
    pub fn admite_dop(&self) -> bool {
        matches!(&self.interno, Interno::Dsd { dec, .. } if dec.admite_dop())
    }

    /// Banda de paso de la conversión de DSD a PCM (ruta de señal).
    pub fn banda_dsd(&self) -> Option<f64> {
        match &self.interno {
            Interno::Dsd { dec, .. } => dec.banda_hz(),
            _ => None,
        }
    }

    pub fn origen(&self) -> &Origen {
        match &self.interno {
            Interno::Sym(d) => d.origen(),
            Interno::Wav { origen, .. } => origen,
            Interno::Ape { dec, .. } => dec.origen(),
            Interno::Dsd { dec, .. } => dec.origen(),
        }
    }

    pub fn ruta(&self) -> &Path {
        match &self.interno {
            Interno::Sym(d) => d.ruta(),
            Interno::Wav { ruta, .. } | Interno::Ape { ruta, .. } | Interno::Dsd { ruta, .. } => ruta,
        }
    }

    /// MD5 del PCM original según el archivo, si lo trae (FLAC).
    pub fn md5_audio(&self) -> Option<[u8; crate::audio::verificacion::BYTES_MD5]> {
        match &self.interno {
            Interno::Sym(d) => d.md5_audio(),
            Interno::Wav { .. } | Interno::Ape { .. } | Interno::Dsd { .. } => None,
        }
    }

    pub fn duracion(&self) -> Option<f64> {
        match &self.interno {
            Interno::Sym(d) => d.duracion(),
            Interno::Wav { dec, .. } => dec.duracion(),
            Interno::Ape { dec, .. } => dec.duracion(),
            Interno::Dsd { dec, .. } => Some(dec.duracion()),
        }
    }

    /// Siguiente bloque intercalado, o `None` al final de la pista.
    pub fn siguiente(&mut self) -> Result<Option<Bloque>, String> {
        let bloque = match &mut self.interno {
            Interno::Sym(d) => d.siguiente(),
            Interno::Wav { dec, .. } => dec.siguiente(),
            Interno::Ape { dec, .. } => dec.siguiente(),
            Interno::Dsd { dec, .. } => dec.siguiente(),
        }?;
        // Un NaN en el historial de un filtro recursivo contamina también los bloques siguientes.
        if let Some(Bloque::Flotante(v)) = &bloque {
            if v.iter().any(|m| !m.is_finite()) {
                return Err("La pista contiene muestras de audio no finitas".into());
            }
        }
        Ok(bloque)
    }

    /// Busca con precisión de muestra. Devuelve la posición en segundos.
    pub fn buscar(&mut self, segundos: f64) -> Result<f64, String> {
        if !segundos.is_finite() {
            return Err("Posición de reproducción no válida".into());
        }
        match &mut self.interno {
            Interno::Sym(d) => d.buscar(segundos),
            Interno::Wav { dec, .. } => dec.buscar(segundos),
            Interno::Ape { dec, .. } => dec.buscar(segundos),
            Interno::Dsd { dec, .. } => dec.buscar(segundos),
        }
    }
}

fn copiar(
    entera: bool,
    buf_entero: &mut Option<SampleBuffer<i32>>,
    buf_flotante: &mut Option<SampleBuffer<f64>>,
    d: AudioBufferRef,
) -> Bloque {
    let especificacion = *d.spec();
    let capacidad = d.capacity() as u64;
    // SampleBuffer mide su capacidad en muestras intercaladas, no en frames.
    let muestras = d.frames() * especificacion.channels.count();
    if entera {
        // SampleBuffer<i32> alinea a la izquierda sin pérdida:
        // 16 bits → v << 16, 24 bits → v << 8 (FLAC ya llega alineado).
        let buf = match buf_entero {
            Some(b) if b.capacity() >= muestras => b,
            _ => buf_entero.insert(SampleBuffer::new(capacidad, especificacion)),
        };
        buf.copy_interleaved_ref(d);
        Bloque::Entero(buf.samples().to_vec())
    } else {
        // Flotante sin recortar: f32 → f64 es exacto.
        let buf = match buf_flotante {
            Some(b) if b.capacity() >= muestras => b,
            _ => buf_flotante.insert(SampleBuffer::new(capacidad, especificacion)),
        };
        buf.copy_interleaved_ref(d);
        Bloque::Flotante(buf.samples().to_vec())
    }
}


#[cfg(test)]
mod pruebas_capacidad {
    use super::*;
    use symphonia::core::audio::{AudioBuffer, Layout, Signal, SignalSpec};

    #[test]
    fn bloques_estereo_de_tamano_variable() {
        let spec = SignalSpec::new_with_layout(48_000, Layout::Stereo);
        for entero in [true, false] {
            let (mut enteros, mut flotantes) = (None, None);
            for frames in [256, 384, 128, 512, 1024] {
                let mut audio = AudioBuffer::<i16>::new(frames, spec);
                audio.render_silence(None);
                let bloque = copiar(entero, &mut enteros, &mut flotantes, AudioBufferRef::S16(std::borrow::Cow::Borrowed(&audio)));
                assert_eq!(bloque.muestras(), frames as usize * 2);
            }
        }
    }
}
