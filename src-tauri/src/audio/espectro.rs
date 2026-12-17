//! Espectro de lo que suena, para el fondo de la gráfica del PEQ (como el
//! analizador del ecualizador paramétrico de FL Studio): sirve para ver las
//! fundamentales y los armónicos de cada instrumento o voz y ecualizar a oído.
//!
//! El hilo de tiempo real (vía `Auditor::procesar`, que ve todo lo que se
//! entrega al DAC en todas las salidas) mete la mezcla mono en un anillo de
//! átomicos, diezmada a ≤ 48 kHz para que los graves tengan resolución a
//! cualquier frecuencia de muestreo. Sin asignaciones ni bloqueos en ese
//! hilo. La interfaz pide el espectro con el comando `espectro` unas 25
//! veces por segundo: ventana de Hann de 8192 muestras + FFT real, reducida a
//! `BANDAS` puntos con separación logarítmica de 20 Hz a 20 kHz.
//!
//! Es lo que llega al DAC, es decir, con la EQ ya aplicada (lo que se oye).
//! Solo lee el audio: no toca la ruta de señal.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

use super::formato::FormatoMuestra;
use super::medidor::muestra;
use super::{AUDIBLE_DESDE_HZ, AUDIBLE_HASTA_HZ, DB_AMPLITUD};

/// Muestras del anillo (potencia de dos): 8192 a 44.1/48 kHz son ~0,17 s,
/// 5,4-5,9 Hz por bin.
pub const N: usize = 8192;
/// Puntos que se envían a la interfaz.
pub const BANDAS: usize = 240;
/// Frecuencia máxima que se analiza: por encima se diezma a la mitad las
/// veces que haga falta.
const FRECUENCIA_ANALISIS_MAX: u32 = 48_000;
/// Muestras que tienen que haber llegado para analizar (un cuarto del anillo).
const MUESTRAS_MIN: usize = N / 4;
/// Suelo en dBFS (también lo que se devuelve en silencio).
pub const SUELO_DB: f32 = -120.0;

#[allow(clippy::declare_interior_mutable_const)]
const CERO: AtomicU32 = AtomicU32::new(0);
static ANILLO: [AtomicU32; N] = [CERO; N];
/// Muestras escritas en total (la siguiente va en `ESCRITAS % N`).
static ESCRITAS: AtomicUsize = AtomicUsize::new(0);
/// Frecuencia de muestreo tras diezmar, y factor de diezmado.
static FS: AtomicU32 = AtomicU32::new(crate::FRECUENCIA_POR_DEFECTO);
/// Estado del diezmado entre llamadas (solo lo toca el hilo de audio):
/// suma acumulada (bits de f32) y cuántas lleva.
static ACUM: AtomicU32 = AtomicU32::new(0);
static CUENTA: AtomicU32 = AtomicU32::new(0);
/// `ESCRITAS` en la lectura anterior: si no ha cambiado, no suena nada.
static LEIDAS: AtomicU64 = AtomicU64::new(u64::MAX);

/// Factor de diezmado para quedarse en ≤ 48 kHz (1 hasta 48 kHz, 2 a 88.2/96, 4 a 176.4/192…).
fn factor(frecuencia: u32) -> u32 {
    let mut d = 1;
    while frecuencia / d > FRECUENCIA_ANALISIS_MAX {
        d *= 2;
    }
    d
}

/// `bytes` son frames completos entregados al driver.
pub fn alimentar(formato: FormatoMuestra, bytes_muestra: usize, canales: usize, frecuencia: u32, bytes: &[u8]) {
    if bytes.is_empty() || canales == 0 || bytes_muestra == 0 || frecuencia == 0 {
        return;
    }
    let d = factor(frecuencia);
    let fs = frecuencia / d;
    if FS.swap(fs, Ordering::Relaxed) != fs {
        // Otra frecuencia: lo anterior ya no vale.
        CUENTA.store(0, Ordering::Relaxed);
        ACUM.store(0, Ordering::Relaxed);
    }
    let bytes_frame = bytes_muestra * canales;
    let mut acum = f32::from_bits(ACUM.load(Ordering::Relaxed));
    let mut cuenta = CUENTA.load(Ordering::Relaxed);
    let mut escritas = ESCRITAS.load(Ordering::Relaxed);
    for frame in bytes.chunks_exact(bytes_frame) {
        // Mezcla mono de los dos primeros canales.
        let l = muestra(formato, &frame[..bytes_muestra]);
        let r = if canales > 1 { muestra(formato, &frame[bytes_muestra..2 * bytes_muestra]) } else { l };
        let v = 0.5 * (l + r);
        acum += if v.is_finite() { v } else { 0.0 };
        cuenta += 1;
        if cuenta >= d {
            ANILLO[escritas % N].store((acum / d as f32).to_bits(), Ordering::Relaxed);
            escritas = escritas.wrapping_add(1);
            acum = 0.0;
            cuenta = 0;
        }
    }
    ACUM.store(acum.to_bits(), Ordering::Relaxed);
    CUENTA.store(cuenta, Ordering::Relaxed);
    ESCRITAS.store(escritas, Ordering::Release);
}

struct Analizador {
    fft: Arc<dyn RealToComplex<f32>>,
    ventana: Vec<f32>,
    entrada: Vec<f32>,
    salida: Vec<realfft::num_complex::Complex<f32>>,
    temporal: Vec<realfft::num_complex::Complex<f32>>,
}

fn analizador() -> &'static Mutex<Analizador> {
    static A: OnceLock<Mutex<Analizador>> = OnceLock::new();
    A.get_or_init(|| {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(N);
        let ventana = (0..N).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos()) as f32).collect();
        let entrada = fft.make_input_vec();
        let salida = fft.make_output_vec();
        let temporal = fft.make_scratch_vec();
        Mutex::new(Analizador { fft, ventana, entrada, salida, temporal })
    })
}

/// Frecuencia (Hz) del punto `i` de `BANDAS`.
pub fn frecuencia_banda(i: usize) -> f64 {
    AUDIBLE_DESDE_HZ * (AUDIBLE_HASTA_HZ / AUDIBLE_DESDE_HZ).powf(i as f64 / (BANDAS - 1) as f64)
}

/// Lectura para la interfaz: `BANDAS` niveles en dBFS (un seno a 0 dBFS da
/// ~0 dB) de 20 Hz a 20 kHz en escala logarítmica. Vacío si no ha llegado
/// audio nuevo desde la lectura anterior.
pub fn tomar() -> Vec<f32> {
    let escritas = ESCRITAS.load(Ordering::Acquire);
    if LEIDAS.swap(escritas as u64, Ordering::Relaxed) == escritas as u64 || escritas < MUESTRAS_MIN {
        return Vec::new();
    }
    let fs = FS.load(Ordering::Relaxed) as f64;
    let Ok(mut a) = analizador().lock() else { return Vec::new() };
    let a = &mut *a;
    // Las N últimas muestras, en orden (las que falten aún, a cero).
    let mut suma_w = 0f32;
    for i in 0..N {
        let k = escritas as i64 - N as i64 + i as i64;
        let v = if k < 0 { 0.0 } else { f32::from_bits(ANILLO[k as usize % N].load(Ordering::Relaxed)) };
        a.entrada[i] = v * a.ventana[i];
        suma_w += a.ventana[i];
    }
    if a.fft.process_with_scratch(&mut a.entrada, &mut a.salida, &mut a.temporal).is_err() {
        return Vec::new();
    }
    // Amplitud de un seno: 2·|X| / Σw.
    let norma = 2.0 / suma_w;
    let mag: Vec<f32> = a.salida.iter().map(|c| c.norm() * norma).collect();
    let hz_bin = fs / N as f64;
    let ultimo = mag.len() - 1;
    (0..BANDAS)
        .map(|i| {
            // Cada punto cubre de la mitad del paso anterior a la del siguiente.
            let f = frecuencia_banda(i);
            let medio = (AUDIBLE_HASTA_HZ / AUDIBLE_DESDE_HZ).powf(0.5 / (BANDAS - 1) as f64);
            let (b0, b1) = (f / medio / hz_bin, f * medio / hz_bin);
            if f >= fs / 2.0 {
                return SUELO_DB;
            }
            let m = if b1.floor() > b0.ceil() {
                // Banda ancha: el bin más alto (los picos de las notas se ven).
                let (i0, i1) = (b0.ceil() as usize, (b1.floor() as usize).min(ultimo));
                mag[i0..=i1.max(i0)].iter().copied().fold(0f32, f32::max)
            } else {
                // Banda más estrecha que un bin (graves): interpolar.
                let b = f / hz_bin;
                let i0 = (b.floor() as usize).min(ultimo);
                let i1 = (i0 + 1).min(ultimo);
                let t = (b - i0 as f64) as f32;
                mag[i0] * (1.0 - t) + mag[i1] * t
            };
            if m > 0.0 { (DB_AMPLITUD as f32 * m.log10()).max(SUELO_DB) } else { SUELO_DB }
        })
        .collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn diezmado() {
        assert_eq!(factor(44_100), 1);
        assert_eq!(factor(48_000), 1);
        assert_eq!(factor(96_000), 2);
        assert_eq!(factor(192_000), 4);
        assert_eq!(factor(384_000), 8);
    }

    #[test]
    fn un_seno_da_su_pico_en_su_frecuencia() {
        // Seno de 1 kHz a −6 dBFS, 96 kHz estéreo en f32 (se diezma a 48 kHz).
        let fs = 96_000u32;
        let mut b = Vec::new();
        for i in 0..(N * 2 + 100) {
            let v = 0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / fs as f64).sin() as f32;
            b.extend_from_slice(&v.to_le_bytes());
            b.extend_from_slice(&v.to_le_bytes());
        }
        for trozo in b.chunks(8 * 480) {
            alimentar(FormatoMuestra::F32, 4, 2, fs, trozo);
        }
        let e = tomar();
        assert_eq!(e.len(), BANDAS);
        let (imax, &vmax) = e.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        let f = frecuencia_banda(imax);
        assert!((f / 1000.0 - 1.0).abs() < 0.04, "pico en {f} Hz");
        // −6 dBFS, con algo de margen por la caída del diezmado y de la ventana.
        assert!((vmax + 6.0).abs() < 1.5, "nivel {vmax} dB");
        // Lejos del tono, muy por debajo.
        let lejos = e[(0..BANDAS).find(|&i| frecuencia_banda(i) > 100.0).unwrap()];
        assert!(lejos < vmax - 50.0, "a 100 Hz: {lejos} dB");
        // Sin audio nuevo: vacío.
        assert!(tomar().is_empty());
    }
}
