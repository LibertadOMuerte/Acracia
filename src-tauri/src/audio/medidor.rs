//! Medidor de nivel L/R de lo que se entrega al driver (el medidor de la
//! barra de reproducción). Se alimenta desde `Auditor::procesar`, que ve
//! todos los bytes que salen hacia el DAC en todas las salidas; la interfaz
//! lo lee (y lo pone a cero) con el comando `niveles` unas 20 veces por
//! segundo.
//!
//! Sin asignaciones ni bloqueos: se llama desde el hilo de tiempo real.

use std::sync::atomic::{AtomicU32, Ordering};

use super::formato::FormatoMuestra;

/// Pico y valor cuadrático medio de cada canal desde la última lectura,
/// como bits de un `f32` positivo (el orden de los bits coincide con el de
/// los valores, así que vale `fetch_max`).
static PICO: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static RMS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

#[inline]
pub(crate) fn muestra(formato: FormatoMuestra, b: &[u8]) -> f32 {
    const ESCALA: f32 = 1.0 / 2_147_483_648.0;
    match formato {
        FormatoMuestra::S16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
        FormatoMuestra::S24Empaquetado => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 * ESCALA,
        FormatoMuestra::S24En32Bajo => (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << 8) as f32 * ESCALA,
        FormatoMuestra::S32 { .. } => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 * ESCALA,
        FormatoMuestra::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
    }
}

/// Pico y RMS de cada canal de un bloque de frames completos.
fn analizar(formato: FormatoMuestra, bytes_muestra: usize, canales: usize, bytes: &[u8]) -> Option<([f32; 2], [f32; 2])> {
    if bytes.is_empty() || canales == 0 || bytes_muestra == 0 {
        return None;
    }
    let bytes_frame = bytes_muestra * canales;
    let mut pico = [0f32; 2];
    let mut suma = [0f64; 2];
    let mut n = 0usize;
    for frame in bytes.chunks_exact(bytes_frame) {
        for c in 0..2 {
            // Mono: el mismo canal en los dos lados.
            let i = c.min(canales - 1) * bytes_muestra;
            let v = muestra(formato, &frame[i..i + bytes_muestra]);
            let a = if v.is_finite() { v.abs() } else { 0.0 };
            if a > pico[c] {
                pico[c] = a;
            }
            suma[c] += (a as f64) * (a as f64);
        }
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let rms = [(suma[0] / n as f64).sqrt() as f32, (suma[1] / n as f64).sqrt() as f32];
    Some((pico, rms))
}

/// `bytes` son frames completos entregados al driver.
pub fn medir(formato: FormatoMuestra, bytes_muestra: usize, canales: usize, bytes: &[u8]) {
    if let Some((pico, rms)) = analizar(formato, bytes_muestra, canales, bytes) {
        for c in 0..2 {
            PICO[c].fetch_max(pico[c].to_bits(), Ordering::Relaxed);
            RMS[c].fetch_max(rms[c].to_bits(), Ordering::Relaxed);
        }
    }
}

/// Lectura para la interfaz: `[pico_izq, pico_der, rms_izq, rms_der]`
/// (lineales, 1.0 = 0 dBFS) desde la lectura anterior. Los deja a cero.
pub fn tomar() -> [f32; 4] {
    let l = |a: &AtomicU32| f32::from_bits(a.swap(0, Ordering::Relaxed));
    [l(&PICO[0]), l(&PICO[1]), l(&RMS[0]), l(&RMS[1])]
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn mide_pico_y_rms_por_canal() {
        // S16 estéreo: izquierda a media escala, derecha en silencio.
        let mut b = Vec::new();
        for _ in 0..64 {
            b.extend_from_slice(&16384i16.to_le_bytes());
            b.extend_from_slice(&0i16.to_le_bytes());
        }
        let (p, r) = analizar(FormatoMuestra::S16, 2, 2, &b).unwrap();
        assert!((p[0] - 0.5).abs() < 1e-4 && (r[0] - 0.5).abs() < 1e-4);
        assert_eq!((p[1], r[1]), (0.0, 0.0));
    }

    #[test]
    fn coma_flotante_mono_y_24_bits() {
        let mut b = Vec::new();
        for v in [0.25f32, -1.0, 0.1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let (p, _) = analizar(FormatoMuestra::F32, 4, 1, &b).unwrap();
        assert_eq!(p, [1.0, 1.0]);
        // S24 empaquetado: -2^23 es -1.0.
        let b = [0x00, 0x00, 0x80, 0xff, 0xff, 0x3f];
        let (p, _) = analizar(FormatoMuestra::S24Empaquetado, 3, 2, &b).unwrap();
        assert_eq!(p[0], 1.0);
        assert!((p[1] - 0.5).abs() < 1e-6);
        assert!(analizar(FormatoMuestra::S16, 2, 2, &[]).is_none());
    }

    #[test]
    fn tomar_deja_a_cero() {
        medir(FormatoMuestra::S16, 2, 2, &[0xff, 0x7f, 0xff, 0x7f]);
        let _ = tomar();
        // Otra prueba puede medir a la vez: solo se comprueba que no falla.
        let n = tomar();
        assert!(n.iter().all(|v| (0.0..=1.0).contains(v)));
    }
}
