//! Monkey's Audio (`.ape`), sin pérdida, con `ape-decoder` (Rust puro).
//!
//! Las muestras salen como en FLAC: enteros `i32` alineados a la izquierda,
//! sin ninguna conversión (16 bits → v << 16, 24 bits → v << 8; 8 bits es
//! PCM sin signo, como en WAV). La búsqueda es exacta a la muestra: se
//! decodifica el cuadro que la contiene y se tira lo de antes.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use ape_decoder::ApeDecoder;

use super::formato::{Bloque, Origen, TipoFuente};

pub struct DecApe {
    dec: ApeDecoder<BufReader<File>>,
    origen: Origen,
    bits: u16,
    /// Siguiente cuadro APE que se decodifica.
    cuadro: u32,
    /// Frames que se tiran del principio del siguiente cuadro (tras buscar).
    saltar: u32,
}

impl DecApe {
    pub fn abrir(ruta: &Path) -> Result<Self, String> {
        let f = File::open(ruta).map_err(|e| format!("No se puede abrir {}: {e}", ruta.display()))?;
        let dec = ApeDecoder::new(BufReader::new(f)).map_err(|e| format!("APE no válido ({}): {e}", ruta.display()))?;
        let i = dec.info();
        let bits = i.bits_per_sample;
        if !matches!(bits, 8 | 16 | 24 | 32) || i.channels == 0 || i.sample_rate == 0 {
            return Err(format!("APE no soportado: {} bits, {} canales", bits, i.channels));
        }
        let origen = Origen {
            frecuencia: i.sample_rate,
            canales: i.channels,
            tipo: TipoFuente::Entera { bits: bits as u32 },
            codec: "APE".into(),
        };
        Ok(DecApe { dec, origen, bits, cuadro: 0, saltar: 0 })
    }

    pub fn origen(&self) -> &Origen {
        &self.origen
    }

    pub fn duracion(&self) -> Option<f64> {
        Some(self.dec.info().total_samples as f64 / self.origen.frecuencia as f64)
    }

    pub fn siguiente(&mut self) -> Result<Option<Bloque>, String> {
        if self.cuadro >= self.dec.total_frames() {
            return Ok(None);
        }
        let pcm = self.dec.decode_frame(self.cuadro).map_err(|e| format!("Error decodificando APE: {e}"))?;
        self.cuadro += 1;
        let mut muestras = convertir(&pcm, self.bits);
        let saltar = (self.saltar as usize * self.origen.canales as usize).min(muestras.len());
        self.saltar = 0;
        muestras.drain(..saltar);
        if muestras.is_empty() {
            return self.siguiente();
        }
        Ok(Some(Bloque::Entero(muestras)))
    }

    /// Busca con precisión de muestra. Devuelve la posición en segundos.
    pub fn buscar(&mut self, segundos: f64) -> Result<f64, String> {
        let fs = self.origen.frecuencia as f64;
        let total = self.dec.info().total_samples;
        let muestra = ((segundos.max(0.0) * fs).round() as u64).min(total);
        if muestra >= total {
            self.cuadro = self.dec.total_frames();
            self.saltar = 0;
            return Ok(total as f64 / fs);
        }
        let r = self.dec.seek(muestra).map_err(|e| format!("No se pudo buscar: {e}"))?;
        self.cuadro = r.frame_index;
        self.saltar = r.skip_samples;
        Ok(r.actual_sample as f64 / fs)
    }
}

/// PCM little-endian intercalado → `i32` alineado a la izquierda.
pub fn convertir(pcm: &[u8], bits: u16) -> Vec<i32> {
    match bits {
        8 => pcm.iter().map(|&b| ((b as i32) - 128) << 24).collect(),
        16 => pcm.chunks_exact(2).map(|c| (i16::from_le_bytes([c[0], c[1]]) as i32) << 16).collect(),
        24 => pcm.chunks_exact(3).map(|c| i32::from_le_bytes([0, c[0], c[1], c[2]])).collect(),
        _ => pcm.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::convertir;

    #[test]
    fn alinea_a_la_izquierda_sin_tocar_los_bits() {
        assert_eq!(convertir(&[0x00, 0x80, 0xff, 0x7f], 16), vec![i16::MIN as i32 * 65536, 0x7fff << 16]);
        assert_eq!(convertir(&[0x01, 0x02, 0xff], 24), vec![0xff020100u32 as i32]);
        assert_eq!(convertir(&[0, 128, 255], 8), vec![i32::MIN, 0, 127 << 24]);
    }
}
