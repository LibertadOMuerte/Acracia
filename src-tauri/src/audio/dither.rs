//! Conformado de ruido para el dither (solo actúa cuando se reducen bits).
//!
//! El cuantizador con realimentación del error da al ruido de cuantización la
//! forma `|A(f)|²`, con `A(z) = 1 + a₁z⁻¹ + … + a_N z⁻ᴺ`. Por el teorema de
//! Gerzon-Craven no se puede bajar el ruido en toda la banda: solo moverlo.
//! Aquí se mueve a donde el oído no lo percibe.
//!
//! En lugar de usar tablas de coeficientes fijas para 44.1 kHz (Lipshitz,
//! Wannamaker…), el filtro se **diseña para cada frecuencia de muestreo y
//! cada resolución de salida**:
//!
//! 1. Peso perceptual `W(f)` = inverso del umbral de audición en silencio
//!    (Terhardt), limitado a `rango` dB sobre su mínimo. El límite es lo que
//!    fija la fuerza del conformado: con `rango` = 0 el peso es plano y sale
//!    TPDF sin conformar.
//! 2. `A(z)` mónico que minimiza la potencia de ruido ponderada
//!    `∫|A|²·W df`. Es el filtro de error de predicción de un proceso con
//!    densidad espectral `W`: se resuelve con Levinson-Durbin sobre la
//!    autocorrelación de `W`, y el resultado es siempre de fase mínima.
//!
//! La fuerza se ajusta a la resolución de destino (`rango_db`): a 16 bits el
//! ruido de cuantización está cerca del umbral de audición y compensa
//! moverlo; a 24 bits ya queda por debajo del ruido analógico de cualquier
//! DAC, y conformarlo solo añadiría energía ultrasónica, así que se usa TPDF
//! plano.

use serde::Serialize;

use super::formato::BITS_S32;
use super::{DB_POTENCIA, HZ_POR_KHZ};

/// Orden del filtro de conformado.
pub const ORDEN: usize = 12;
/// Frecuencias en las que se evalúa el peso perceptual (de 0 a Nyquist).
const PUNTOS: usize = 2048;
/// El umbral de audición se evalúa desde aquí (por debajo crece sin fin).
const UMBRAL_DESDE_HZ: f64 = 10.0;
/// Fuerza del conformado según los bits de destino: 5 dB por bit por debajo
/// de 24 (desde 24 bits, nada), con 40 dB como máximo.
const BITS_SIN_CONFORMADO: i32 = 24;
const RANGO_DB_POR_BIT: i32 = 5;
const RANGO_MAX_DB: i32 = 40;
/// Carga de la diagonal de la autocorrelación para que Levinson-Durbin sea
/// estable.
const REGULARIZACION: f64 = 1e-9;

/// Umbral de audición en silencio (Terhardt, 1979), en dB SPL.
fn umbral_db(hz: f64) -> f64 {
    let k = hz.max(UMBRAL_DESDE_HZ) / HZ_POR_KHZ;
    3.64 * k.powf(-0.8) - 6.5 * (-0.6 * (k - 3.3).powi(2)).exp() + 1e-3 * k.powi(4)
}

/// Margen (dB) entre el punto más sensible del oído y el máximo que se deja
/// subir el ruido, según los bits de destino: 16 bits → 40 dB, 20 → 20 dB,
/// 24 o más → 0 (sin conformado).
pub fn rango_db(bits: u32) -> f64 {
    ((BITS_SIN_CONFORMADO - bits.min(BITS_S32) as i32) * RANGO_DB_POR_BIT).clamp(0, RANGO_MAX_DB) as f64
}

/// Peso perceptual en `PUNTOS` frecuencias equiespaciadas de 0 a Nyquist.
fn pesos(frecuencia: u32, rango: f64) -> Vec<f64> {
    let nyquist = frecuencia as f64 / 2.0;
    let umbral: Vec<f64> = (0..PUNTOS).map(|i| umbral_db((i as f64 + 0.5) / PUNTOS as f64 * nyquist)).collect();
    let minimo = umbral.iter().cloned().fold(f64::INFINITY, f64::min);
    umbral.iter().map(|t| 10f64.powf(-t.min(minimo + rango) / DB_POTENCIA)).collect()
}

/// Coeficientes `a₁…a_N` de `A(z)` para la frecuencia y el rango dados.
pub fn disenar(frecuencia: u32, rango: f64) -> [f64; ORDEN] {
    let w = pesos(frecuencia, rango);
    // Autocorrelación del proceso con densidad espectral W.
    let mut r = [0.0f64; ORDEN + 1];
    for (k, rk) in r.iter_mut().enumerate() {
        *rk = w
            .iter()
            .enumerate()
            .map(|(i, wi)| wi * (std::f64::consts::PI * k as f64 * (i as f64 + 0.5) / PUNTOS as f64).cos())
            .sum::<f64>()
            / PUNTOS as f64;
    }
    r[0] *= 1.0 + REGULARIZACION;
    // Levinson-Durbin.
    let mut a = [0.0f64; ORDEN + 1];
    a[0] = 1.0;
    let mut error = r[0];
    for i in 1..=ORDEN {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / error;
        let anterior = a;
        for j in 1..i {
            a[j] = anterior[j] + k * anterior[i - j];
        }
        a[i] = k;
        error *= 1.0 - k * k;
    }
    let mut c = [0.0; ORDEN];
    c.copy_from_slice(&a[1..]);
    c
}

/// Efecto del conformado frente a un dither plano de la misma amplitud.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Medida {
    /// Ruido ponderado por el umbral de audición (negativo = menos audible).
    pub audible_db: f64,
    /// Potencia total de ruido en toda la banda (siempre ≥ 0).
    pub total_db: f64,
    /// Máximo de `|A(f)|²` (normalmente en ultrasonidos o cerca de Nyquist).
    pub pico_db: f64,
}

/// `|A(f)|²` en `hz`.
pub fn respuesta(a: &[f64; ORDEN], frecuencia: u32, hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / frecuencia as f64;
    let (mut re, mut im) = (1.0, 0.0);
    for (k, c) in a.iter().enumerate() {
        let fase = w * (k + 1) as f64;
        re += c * fase.cos();
        im -= c * fase.sin();
    }
    re * re + im * im
}

pub fn medir(a: &[f64; ORDEN], frecuencia: u32) -> Medida {
    let nyquist = frecuencia as f64 / 2.0;
    let (mut ponderado, mut peso, mut total, mut pico) = (0.0, 0.0, 0.0, 0.0f64);
    for i in 0..PUNTOS {
        let hz = (i as f64 + 0.5) / PUNTOS as f64 * nyquist;
        let p = respuesta(a, frecuencia, hz);
        let w = 10f64.powf(-umbral_db(hz) / DB_POTENCIA);
        ponderado += p * w;
        peso += w;
        total += p;
        pico = pico.max(p);
    }
    Medida {
        audible_db: DB_POTENCIA * (ponderado / peso).log10(),
        total_db: DB_POTENCIA * (total / PUNTOS as f64).log10(),
        pico_db: DB_POTENCIA * pico.log10(),
    }
}

/// Realimentación del error de cuantización, un historial por canal.
#[derive(Debug, Clone)]
pub struct Conformador {
    a: [f64; ORDEN],
    historia: Vec<[f64; ORDEN]>,
    pub frecuencia: u32,
    pub bits: u32,
    pub medida: Medida,
}

impl Conformador {
    /// `None` si a esa resolución no compensa conformar (24 bits o más).
    pub fn new(frecuencia: u32, bits: u32, canales: u16) -> Option<Self> {
        let rango = rango_db(bits);
        if rango <= 0.0 {
            return None;
        }
        let a = disenar(frecuencia, rango);
        Some(Conformador {
            a,
            historia: vec![[0.0; ORDEN]; canales.max(1) as usize],
            frecuencia,
            bits,
            medida: medir(&a, frecuencia),
        })
    }

    pub fn coeficientes(&self) -> &[f64; ORDEN] {
        &self.a
    }

    /// Corrección que se suma a la muestra antes de cuantizar.
    #[inline]
    pub fn correccion(&self, canal: usize) -> f64 {
        let h = &self.historia[canal];
        let mut s = 0.0;
        for (coeficiente, error) in self.a.iter().zip(h) {
            s += coeficiente * error;
        }
        s
    }

    /// Guarda el error total (salida cuantizada − entrada del cuantizador).
    #[inline]
    pub fn registrar(&mut self, canal: usize, error: f64) {
        let h = &mut self.historia[canal];
        h.copy_within(0..ORDEN - 1, 1);
        h[0] = error;
    }

    pub fn reiniciar(&mut self) {
        for h in &mut self.historia {
            *h = [0.0; ORDEN];
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn fuerza_segun_los_bits() {
        assert_eq!(rango_db(16), 40.0);
        assert_eq!(rango_db(20), 20.0);
        assert_eq!(rango_db(24), 0.0);
        assert_eq!(rango_db(32), 0.0);
        assert!(Conformador::new(44100, 24, 2).is_none());
        assert!(Conformador::new(44100, 16, 2).is_some());
    }

    #[test]
    fn mueve_el_ruido_fuera_de_la_zona_sensible() {
        for fs in [44100, 48000, 88200, 96000, 176400, 192000, 384000] {
            let m = Conformador::new(fs, 16, 2).unwrap().medida;
            assert!(m.audible_db < -14.0, "{fs}: {m:?}");
            // El coste: más ruido total, pero acotado.
            assert!(m.total_db > 0.0 && m.total_db < 15.0, "{fs}: {m:?}");
            assert!(m.pico_db < 21.0, "{fs}: {m:?}");
            let suave = Conformador::new(fs, 20, 2).unwrap().medida;
            assert!(suave.audible_db < -7.0 && suave.total_db < 4.0, "{fs}: {suave:?}");
        }
    }

    #[test]
    fn fase_minima_y_gerzon_craven() {
        // La media del logaritmo de |A|² sobre toda la banda es 0 dB si (y
        // solo si) A es mónico y de fase mínima.
        for fs in [44100, 96000, 192000] {
            let a = disenar(fs, 40.0);
            let n = 8192;
            let media: f64 =
                (0..n).map(|i| respuesta(&a, fs, (i as f64 + 0.5) / n as f64 * fs as f64 / 2.0).ln()).sum::<f64>() / n as f64;
            assert!(media.abs() < 1e-3, "{fs}: {media}");
        }
    }
}
