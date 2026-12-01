//! Opus (Ogg Opus, `.opus`).
//!
//! Symphonia 0.5 lee las páginas Ogg y entrega los paquetes Opus, pero no
//! trae decodificador. Los paquetes los decodifica `symphonia-opus` (Rust
//! puro, pasa las pruebas de conformidad del IETF), que está hecho para
//! Symphonia 0.6: aquí solo se traduce de una versión a la otra.
//!
//! Gapless: como en MP4, el recorte se hace en `decodificador.rs` con un
//! `Recorte`. El retardo es el `pre-skip` de la cabecera `OpusHead` y el final
//! sale de la posición de la última página Ogg (RFC 7845 §4).
//! La ganancia de salida de la cabecera (Q7.8) la aplica el decodificador.
//! Las muestras salen en coma flotante, sin recortar, siempre a 48 kHz.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use symphonia_core_06 as s6;
use s6::codecs::audio::well_known::CODEC_ID_OPUS;
use s6::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};

use super::retardo_mp4::Recorte;

/// Frames que se decodifican antes del punto buscado y se tiran. El RFC 7845
/// (§4.6) pide 80 ms, pero con 80 ms quedan diferencias de −55 dB durante
/// 0,1 s; con un segundo lo que sale tras buscar es bit a bit igual que
/// decodificando desde el principio, y cuesta milisegundos.
pub const PREROLL: u64 = 48_000;

pub struct DecOpus {
    dec: symphonia_opus::OpusDecoder,
    muestras: Vec<f32>,
}

impl DecOpus {
    /// `cabecera`: el paquete `OpusHead` (los `extra_data` del Ogg).
    pub fn nuevo(cabecera: &[u8]) -> Result<Self, String> {
        let mut p = AudioCodecParameters::new();
        p.for_codec(CODEC_ID_OPUS).with_sample_rate(48_000).with_extra_data(cabecera.to_vec().into_boxed_slice());
        let dec = symphonia_opus::OpusDecoder::try_new(&p, &AudioDecoderOptions::default())
            .map_err(|e| format!("Opus: {e}"))?;
        Ok(DecOpus { dec, muestras: Vec::new() })
    }

    /// Decodifica un paquete. Devuelve las muestras intercaladas en `f64`
    /// (f32 → f64 es exacto), o `None` si el paquete está dañado.
    pub fn decodificar(&mut self, datos: &[u8], duracion: u64) -> Option<Vec<f64>> {
        let paquete = s6::packet::PacketRef::new(0, s6::units::Timestamp::from(0u32), s6::units::Duration::from(duracion), datos);
        let salida = self.dec.decode_ref(&paquete).ok()?;
        salida.copy_to_vec_interleaved::<f32>(&mut self.muestras);
        Some(self.muestras.iter().map(|&x| x as f64).collect())
    }

    pub fn reiniciar(&mut self) {
        self.dec.reset();
    }
}

/// Lee una página Ogg en `pos`: (posición granular, número de serie,
/// longitud total de la página).
fn pagina(b: &[u8]) -> Option<(u64, u32, usize)> {
    if b.len() < 27 || &b[..4] != b"OggS" {
        return None;
    }
    let granulo = u64::from_le_bytes(b[6..14].try_into().ok()?);
    let serie = u32::from_le_bytes(b[14..18].try_into().ok()?);
    let segmentos = b[26] as usize;
    if b.len() < 27 + segmentos {
        return None;
    }
    let cuerpo: usize = b[27..27 + segmentos].iter().map(|&x| x as usize).sum();
    Some((granulo, serie, 27 + segmentos + cuerpo))
}

/// Retardo (`pre-skip`) y frames válidos de un Ogg Opus, leyendo solo la
/// primera página y el final del archivo. `None` si no es Ogg Opus.
pub fn recorte(ruta: &Path) -> Option<Recorte> {
    let mut f = std::fs::File::open(ruta).ok()?;
    let mut inicio = vec![0u8; 512];
    let n = f.read(&mut inicio).ok()?;
    inicio.truncate(n);
    let (_, serie, _) = pagina(&inicio)?;
    let i = inicio.windows(8).position(|w| w == b"OpusHead")?;
    let pre_skip = u16::from_le_bytes(inicio.get(i + 10..i + 12)?.try_into().ok()?) as u64;
    // La última página de este flujo: se busca «OggS» hacia atrás en los
    // últimos 64 KB (una página ocupa como mucho 65 307 bytes).
    let largo = f.metadata().ok()?.len();
    let desde = largo.saturating_sub(65_536 + 65_307);
    f.seek(SeekFrom::Start(desde)).ok()?;
    let mut cola = Vec::new();
    f.read_to_end(&mut cola).ok()?;
    let mut ultimo = None;
    let mut j = 0;
    while j + 27 <= cola.len() {
        if &cola[j..j + 4] == b"OggS" {
            if let Some((g, s, l)) = pagina(&cola[j..]) {
                if s == serie && g != u64::MAX && j + l <= cola.len() {
                    ultimo = Some(g);
                    j += l;
                    continue;
                }
            }
        }
        j += 1;
    }
    let total = ultimo?;
    Some(Recorte { retardo: pre_skip, validos: Some(total.saturating_sub(pre_skip)), fuente: "OpusHead+granulo" })
}
