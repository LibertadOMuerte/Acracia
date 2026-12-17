//! Remodulación a DSD: la señal PCM en coma flotante (ya ecualizada) vuelve
//! a ser un flujo de 1 bit para salir por DoP, a la misma frecuencia de DSD
//! que la pista original (DSD64 sigue siendo DSD64).
//!
//! 1. Sobremuestreo ×4 (176.4 → 705.6 kHz) con un FIR de Kaiser polifásico
//!    (plano hasta 60 kHz, 120 dB de rechazo de las imágenes).
//! 2. Interpolación lineal hasta la frecuencia del DSD (×4 en DSD64): las
//!    imágenes que deja caen por encima de 600 kHz, muy por debajo del ruido
//!    del propio modulador a esas frecuencias.
//! 3. Modulador sigma-delta de 6.º orden con realimentación del error y un
//!    cuantizador de 1 bit (el 7.º da 2 dB menos de ruido pero se
//!    desestabiliza a 0 dBFS; el 6.º aguanta a 0 dBFS y recortando). La función de transferencia del ruido tiene los
//!    ceros óptimos (raíces de Legendre) repartidos en 0–20 kHz y los polos
//!    de tipo Butterworth con ganancia máxima 1.4 (criterio de Lee); va en
//!    secciones de 2.º orden en coma flotante de 64 bits.
//!
//! Escala: 0 dBFS de PCM = 0 dB SACD = modulación del 50 % (lo mismo que
//! usa la conversión de DSD a PCM, `dsd.rs`, al revés), así que encender o
//! apagar la EQ no cambia el volumen. La entrada se limita a ±0 dBFS (como
//! la salida PCM) y el modulador nunca pasa del 50 %, con margen de sobra
//! hasta su límite de estabilidad. Si aun así se desestabilizara (no debe),
//! se reinicia al momento en lugar de sacar ruido fuerte.

use super::cache_disenos::CacheDisenos;
use std::sync::Arc;

use super::dsd::{BITS_DSD_POR_PALABRA, DESPLAZA_BYTE_MEDIO};
use super::formato::{XORSHIFT_A, XORSHIFT_B, XORSHIFT_C};
use super::remuestreo::{coeficientes_paso_bajo, KAISER_BASE_LONGITUD_DB, KAISER_PENDIENTE_LONGITUD};

/// Orden del modulador.
pub const ORDEN: usize = 6;
/// Ganancia máxima de la función de transferencia del ruido. Con 1.5 hay
/// 2–3 dB menos de ruido, pero una entrada recortada a 0 dBFS (casi
/// cuadrada) llegaba a desestabilizarlo en DSD128 y DSD512; 1.4 deja margen
/// (ver `estable_al_limite_y_con_sobrecarga`).
const H_INF: f64 = 1.4;
/// Banda en la que se reparten los ceros del ruido.
const BANDA_HZ: f64 = 20_000.0;
/// Factor del sobremuestreo con FIR.
const FACTOR_FIR: usize = 4;
/// Por encima de esto el modulador se considera inestable.
const LIMITE_INESTABLE: f64 = 8.0;
/// Escala: 0 dBFS de PCM = modulación del 50 %.
const ESCALA: f64 = 0.5;

/// Raíces de Legendre: ceros óptimos (fracción de la banda) para 5, 6 y 7
/// o más polos.
const RAICES_LEGENDRE_5: [f64; 3] = [0.0, 0.5384693101056831, 0.906179845938664];
const RAICES_LEGENDRE_6: [f64; 3] = [0.2386191860831969, 0.6612093864662645, 0.932469514203152];
const RAICES_LEGENDRE_7: [f64; 4] = [0.0, 0.4058451513773972, 0.7415311855993945, 0.9491079123427585];
/// Búsqueda de los polos: intervalo de partida y pasos de la bisección.
const BISECCION_DESDE: f64 = 1e-9;
const BISECCION_HASTA: f64 = 1.0;
const BISECCION_PASOS: usize = 200;
/// Por debajo de esto la parte imaginaria de un polo cuenta como cero.
const TOLERANCIA_IMAGINARIA: f64 = 1e-12;

/// FIR del sobremuestreo: plano hasta 60 kHz a 176.4 kHz (lo mismo en
/// proporción a 192 kHz), con este rechazo de las imágenes.
const PASO_REFERENCIA_HZ: f64 = 60_000.0;
const PCM_REFERENCIA_HZ: f64 = 176_400.0;
const RECHAZO_FIR_DB: f64 = 120.0;
/// Diseños del FIR que se guardan.
const MAX_DISENOS: usize = 8;

/// Ruido de ±1·10⁻⁷ (−140 dB, de pico a pico 2·10⁻⁷) que rompe los ciclos
/// límite en silencio sin oírse; su semilla y lo que la cambia por canal.
const RUIDO_PICO_A_PICO: f64 = 2e-7;
const SEMILLA_RUIDO: u64 = 0x2545_F491_4F6C_DD1D;
const MEZCLA_CANAL: u64 = 0x9E37_79B9_7F4A_7C15;
/// Bits de DSD de una palabra DoP.
const MASCARA_PALABRA: u32 = (1 << BITS_DSD_POR_PALABRA) - 1;
/// Con al menos tantos bits por bloque, cada canal se modula en su hilo.
const PARALELO_BITS: usize = 1 << 17;

/// Raíces de Legendre: ceros óptimos (fracción de la banda).
fn ceros_optimos(orden: usize) -> &'static [f64] {
    match orden {
        5 => &RAICES_LEGENDRE_5,
        6 => &RAICES_LEGENDRE_6,
        _ => &RAICES_LEGENDRE_7,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct C(f64, f64);

impl C {
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C((self.0 * o.0 + self.1 * o.1) / d, (self.1 * o.0 - self.0 * o.1) / d)
    }
    fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
    fn sqrt(self) -> C {
        let r = self.abs();
        let re = ((r + self.0) / 2.0).max(0.0).sqrt();
        let im = ((r - self.0) / 2.0).max(0.0).sqrt();
        C(re, if self.1 < 0.0 { -im } else { im })
    }
    fn expj(w: f64) -> C {
        C(w.cos(), w.sin())
    }
}

/// Sección de 2.º orden (o de 1.º si `b2 == a2 == 0`) del filtro del ruido:
/// (1 + b1·z⁻¹ + b2·z⁻²) / (1 + a1·z⁻¹ + a2·z⁻²).
#[derive(Clone, Copy, Debug)]
struct Seccion {
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

/// Diseño del filtro del ruido para una frecuencia de DSD.
fn diseno_ntf(frecuencia: u32, orden: usize, h_inf: f64) -> Vec<Seccion> {
    let banda = 2.0 * std::f64::consts::PI * BANDA_HZ / frecuencia as f64;
    let mut angulos: Vec<f64> = Vec::new();
    for &r in ceros_optimos(orden) {
        if r == 0.0 {
            angulos.push(0.0);
        } else {
            angulos.push(r * banda);
            angulos.push(-r * banda);
        }
    }
    let ceros: Vec<C> = angulos.iter().map(|&w| C::expj(w)).collect();
    let polos_de = |x: f64| -> Vec<C> {
        let me2 = -0.5 * x.powf(2.0 / orden as f64);
        (1..=orden)
            .map(|k| {
                let w = (2 * k - 1) as f64 * std::f64::consts::PI / orden as f64;
                let mb2 = C(1.0, 0.0).sub(C(-me2, 0.0).mul(C::expj(w)));
                let p = mb2.sub(mb2.mul(mb2).sub(C(1.0, 0.0)).sqrt());
                if p.abs() > 1.0 {
                    C(1.0, 0.0).div(p)
                } else {
                    p
                }
            })
            .collect()
    };
    let ganancia_nyquist = |polos: &[C]| -> f64 {
        let m = C(-1.0, 0.0);
        let mut h = C(1.0, 0.0);
        for (z, p) in ceros.iter().zip(polos) {
            h = h.mul(m.sub(*z)).div(m.sub(*p));
        }
        h.abs()
    };
    // |NTF(−1)| crece con x: bisección (en escala logarítmica).
    let (mut lo, mut hi) = (BISECCION_DESDE, BISECCION_HASTA);
    for _ in 0..BISECCION_PASOS {
        let m = (lo * hi).sqrt();
        if ganancia_nyquist(&polos_de(m)) > h_inf {
            hi = m;
        } else {
            lo = m;
        }
    }
    let mut polos = polos_de(lo);
    // Pares conjugados (parte imaginaria positiva) y el polo real.
    polos.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let mut secciones = Vec::new();
    let pares_z: Vec<f64> = angulos.iter().copied().filter(|&w| w > 0.0).collect();
    let pares_p: Vec<C> = polos.iter().copied().filter(|p| p.1 > TOLERANCIA_IMAGINARIA).collect();
    for (w, p) in pares_z.iter().zip(&pares_p) {
        secciones.push(Seccion { b1: -2.0 * w.cos(), b2: 1.0, a1: -2.0 * p.0, a2: p.0 * p.0 + p.1 * p.1 });
    }
    if orden % 2 == 1 {
        let real = polos.iter().find(|p| p.1.abs() <= TOLERANCIA_IMAGINARIA).map_or(0.0, |p| p.0);
        secciones.push(Seccion { b1: -1.0, b2: 0.0, a1: -real, a2: 0.0 });
    }
    secciones
}

/// Prototipo del FIR ×4 (a 705.6 kHz para la familia de 44.1 kHz).
fn diseno_fir(pcm: u32) -> Arc<Vec<f64>> {
    static CACHE: CacheDisenos<u32, Vec<f64>> = CacheDisenos::nueva(MAX_DISENOS);
    CACHE.obtener(pcm, || calcular_fir(pcm))
}

fn calcular_fir(pcm: u32) -> Vec<f64> {
    let fs = (pcm as usize * FACTOR_FIR) as f64;
    let paso = PASO_REFERENCIA_HZ * pcm as f64 / PCM_REFERENCIA_HZ;
    let corte = pcm as f64 - paso;
    let rechazo = RECHAZO_FIR_DB;
    let n = ((rechazo - KAISER_BASE_LONGITUD_DB) / (KAISER_PENDIENTE_LONGITUD * 2.0 * std::f64::consts::PI * (corte - paso) / fs)).ceil() as usize;
    let n = n.div_ceil(FACTOR_FIR) * FACTOR_FIR;
    coeficientes_paso_bajo(n, (paso + corte) / 2.0 / fs, rechazo, FACTOR_FIR as f64)
}

/// Modulador de un canal.
#[derive(Clone)]
struct Canal {
    /// Estado de cada sección (s1, s2).
    estado: Vec<(f64, f64)>,
    /// Últimas muestras PCM (anillo duplicado) para el FIR.
    historia: Vec<f64>,
    pos: usize,
    /// Última muestra a 705.6 kHz (para interpolar).
    previa: f64,
    /// Bits acumulados para la palabra DoP (16 por palabra).
    bits: u32,
    /// Generador del ruido de −140 dB (uno por canal: van en paralelo).
    azar: u64,
}

/// Lo que comparten los canales al modular un bloque.
#[derive(Clone, Copy)]
struct Parametros<'a> {
    fir: &'a [f64],
    secciones: &'a [Seccion],
    lineal: usize,
    canales: usize,
}

impl Parametros<'_> {
    /// Modula el canal `c` de `pcm` (intercalado): sus palabras DoP, las
    /// muestras recortadas y los reinicios.
    fn canal(&self, canal: &mut Canal, pcm: &[f64], c: usize, frames: usize) -> (Vec<i32>, u64, u64) {
        let n = self.fir.len() / FACTOR_FIR;
        let lineal = self.lineal;
        let mut salida = Vec::with_capacity(frames * FACTOR_FIR * lineal / BITS_DSD_POR_PALABRA as usize);
        let (mut recortadas, mut reinicios) = (0u64, 0u64);
        let mut azar = canal.azar;
        for i in 0..frames {
            let x = pcm[i * self.canales + c];
            let x = if x.is_finite() { x } else { 0.0 };
            let xc = x.clamp(-1.0, 1.0);
            if xc != x {
                recortadas += 1;
            }
            canal.pos = if canal.pos == 0 { n - 1 } else { canal.pos - 1 };
            canal.historia[canal.pos] = xc * ESCALA;
            canal.historia[canal.pos + n] = xc * ESCALA;
            let mut cuenta = 0usize;
            for fase in 0..FACTOR_FIR {
                // Polifásico: la fase `fase` usa h[fase], h[fase + 4]…
                let v = &canal.historia[canal.pos..canal.pos + n];
                let mut y = 0.0;
                for (k, &m) in v.iter().enumerate() {
                    y += m * self.fir[k * FACTOR_FIR + fase];
                }
                let previa = canal.previa;
                canal.previa = y;
                for j in 1..=lineal {
                    // Ruido de ±1·10⁻⁷ (−140 dB): rompe los ciclos límite
                    // en silencio sin oírse.
                    azar ^= azar << XORSHIFT_A;
                    azar ^= azar >> XORSHIFT_B;
                    azar ^= azar << XORSHIFT_C;
                    let ruido = ((azar >> (u64::BITS - f64::MANTISSA_DIGITS)) as f64 / (1u64 << f64::MANTISSA_DIGITS) as f64 - 0.5) * RUIDO_PICO_A_PICO;
                    // La sobreoscilación del FIR con una entrada recortada
                    // también se limita: el modulador nunca pasa del 50 %.
                    let u = (previa + (y - previa) * j as f64 / lineal as f64).clamp(-ESCALA, ESCALA) + ruido;
                    let bit = modular(self.secciones, &mut canal.estado, u, &mut reinicios);
                    canal.bits = canal.bits << 1 | bit;
                    cuenta += 1;
                    if cuenta % BITS_DSD_POR_PALABRA as usize == 0 {
                        // Los 16 bits de DSD, sobre el byte bajo de la palabra.
                        salida.push(((canal.bits & MASCARA_PALABRA) << DESPLAZA_BYTE_MEDIO) as i32);
                    }
                }
            }
        }
        canal.azar = azar;
        (salida, recortadas, reinicios)
    }
}

/// Remodulador de PCM a DSD empaquetado en palabras DoP (sin marcador: lo
/// pone el motor, que lleva la alternancia de pista en pista).
pub struct Remodulador {
    pub frecuencia_pcm: u32,
    pub frecuencia_dsd: u32,
    canales: usize,
    secciones: Vec<Seccion>,
    fir: Arc<Vec<f64>>,
    /// Muestras de DSD por cada muestra a 705.6 kHz.
    lineal: usize,
    estado: Vec<Canal>,
    /// Muestras de entrada recortadas a ±0 dBFS.
    pub recortadas: u64,
    /// Veces que hubo que reiniciar el modulador por inestable.
    pub reinicios: u64,
}

impl Remodulador {
    /// `frecuencia_pcm`: 176 400 o 192 000. `frecuencia_dsd`: la del DSD de
    /// salida (múltiplo de 16 × `frecuencia_pcm` / 4… : DSD64 o más).
    pub fn new(frecuencia_pcm: u32, frecuencia_dsd: u32, canales: usize) -> Result<Self, String> {
        Self::con_ntf(frecuencia_pcm, frecuencia_dsd, canales, ORDEN, H_INF)
    }

    pub(crate) fn con_ntf(frecuencia_pcm: u32, frecuencia_dsd: u32, canales: usize, orden: usize, h_inf: f64) -> Result<Self, String> {
        let por_muestra = frecuencia_dsd as usize / (frecuencia_pcm as usize * FACTOR_FIR);
        if por_muestra == 0 || por_muestra * frecuencia_pcm as usize * FACTOR_FIR != frecuencia_dsd as usize {
            return Err(format!("No se puede remodular de {frecuencia_pcm} Hz a DSD de {frecuencia_dsd} Hz"));
        }
        let fir = diseno_fir(frecuencia_pcm);
        let n = fir.len() / FACTOR_FIR;
        let secciones = diseno_ntf(frecuencia_dsd, orden, h_inf);
        let orden = secciones.len();
        let canal = |c: usize| Canal {
            estado: vec![(0.0, 0.0); orden],
            historia: vec![0.0; 2 * n],
            pos: 0,
            previa: 0.0,
            bits: 0,
            azar: SEMILLA_RUIDO ^ (c as u64 + 1).wrapping_mul(MEZCLA_CANAL),
        };
        let estado = (0..canales).map(canal).collect();
        Ok(Remodulador {
            frecuencia_pcm,
            frecuencia_dsd,
            canales,
            secciones,
            fir,
            lineal: por_muestra,
            estado,
            recortadas: 0,
            reinicios: 0,
        })
    }

    pub fn canales(&self) -> usize {
        self.canales
    }

    /// ¿Sirve para seguir (gapless) con otra pista?
    pub fn sirve(&self, frecuencia_pcm: u32, frecuencia_dsd: u32, canales: usize) -> bool {
        self.frecuencia_pcm == frecuencia_pcm && self.frecuencia_dsd == frecuencia_dsd && self.canales == canales
    }

    /// Frecuencia de las palabras DoP que salen.
    pub fn frecuencia_dop(&self) -> u32 {
        self.frecuencia_dsd / BITS_DSD_POR_PALABRA
    }

    /// Olvida todo (búsqueda, salto): empieza de cero.
    pub fn reiniciar(&mut self) {
        for c in &mut self.estado {
            c.estado.iter_mut().for_each(|s| *s = (0.0, 0.0));
            c.historia.iter_mut().for_each(|v| *v = 0.0);
            c.previa = 0.0;
            c.bits = 0;
        }
    }

    /// Modula `pcm` (intercalado, a `frecuencia_pcm`) y añade a `salida`
    /// las palabras DoP (intercaladas, 24 bits alineados a la izquierda,
    /// marcador a cero). Cada frame de entrada da `lineal / 4` palabras por
    /// canal (1 en DSD64, 2 en DSD128…), así que nunca queda media palabra.
    /// Con DSD256 o DSD512 cada canal va en su propio hilo (son decenas de
    /// millones de bits por segundo y canal).
    pub fn procesar(&mut self, pcm: &[f64], salida: &mut Vec<i32>) {
        let canales = self.canales.max(1);
        let frames = pcm.len() / canales;
        let palabras = FACTOR_FIR * self.lineal / BITS_DSD_POR_PALABRA as usize;
        let p = Parametros { fir: &self.fir, secciones: &self.secciones, lineal: self.lineal, canales };
        let mut por_canal: Vec<(Vec<i32>, u64, u64)> = Vec::with_capacity(canales);
        if canales > 1 && frames * self.lineal * FACTOR_FIR >= PARALELO_BITS {
            std::thread::scope(|ambito| {
                let hilos: Vec<_> = self
                    .estado
                    .iter_mut()
                    .enumerate()
                    .map(|(c, canal)| ambito.spawn(move || p.canal(canal, pcm, c, frames)))
                    .collect();
                por_canal.extend(hilos.into_iter().map(|h| h.join().expect("hilo del modulador")));
            });
        } else {
            for (c, canal) in self.estado.iter_mut().enumerate() {
                por_canal.push(p.canal(canal, pcm, c, frames));
            }
        }
        salida.reserve(frames * palabras * canales);
        for i in 0..frames * palabras {
            for (v, _, _) in &por_canal {
                salida.push(v[i]);
            }
        }
        for (_, recortadas, reinicios) in por_canal {
            self.recortadas += recortadas;
            self.reinicios += reinicios;
        }
    }

    /// Cola del FIR al final de la reproducción: silencio por la entrada
    /// hasta que sale todo lo que retenía.
    pub fn terminar(&mut self, salida: &mut Vec<i32>) {
        let n = self.fir.len() / FACTOR_FIR;
        let ceros = vec![0.0; n * self.canales];
        self.procesar(&ceros, salida);
    }
}

/// Un paso del modulador: entrada `x` (escala de modulación, ±1 = 100 %),
/// devuelve el bit (1 = +1).
#[inline]
fn modular(secciones: &[Seccion], estado: &mut [(f64, f64)], x: f64, reinicios: &mut u64) -> u32 {
    let mut u = x;
    for s in estado.iter() {
        u += s.0;
    }
    if !u.is_finite() || u.abs() >= LIMITE_INESTABLE {
        estado.iter_mut().for_each(|s| *s = (0.0, 0.0));
        *reinicios += 1;
        u = x;
    }
    let y = if u >= 0.0 { 1.0 } else { -1.0 };
    let mut e = y - u;
    for (s, c) in estado.iter_mut().zip(secciones) {
        let salida = e + s.0;
        s.0 = c.b1 * e - c.a1 * salida + s.1;
        s.1 = c.b2 * e - c.a2 * salida;
        e = salida;
    }
    (y > 0.0) as u32
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::dsd::{diseno, frecuencia_pcm, Conversor};

    /// Remodula `pcm` (mono) y lo vuelve a convertir a PCM con el mismo
    /// conversor que los DSD. Devuelve el PCM de vuelta y el remodulador.
    pub(super) fn ida_y_vuelta(pcm: &[f64], fs_dsd: u32) -> (Vec<f64>, Remodulador) {
        let fs = frecuencia_pcm(fs_dsd);
        let mut r = Remodulador::new(fs, fs_dsd, 1).unwrap();
        let mut palabras = Vec::new();
        r.procesar(pcm, &mut palabras);
        let bytes: Vec<u8> = palabras.iter().flat_map(|&w| [(w >> 16) as u8, (w >> 8) as u8]).collect();
        let mut c = Conversor::new(diseno(fs_dsd, fs), 1);
        let mut v = Vec::new();
        c.procesar(std::slice::from_ref(&bytes), bytes.len(), &mut v);
        (v, r)
    }

    /// Frecuencia de prueba centrada en un bin de la DFT de 16384 puntos
    /// (sin fugas con ventana rectangular).
    pub(super) fn f_prueba(fs: f64) -> f64 {
        93.0 * fs / 16384.0
    }

    /// Relación señal/(ruido + distorsión) en 20 Hz–20 kHz de un seno de
    /// frecuencia `f_prueba`: DFT de 16384 puntos por tramos.
    pub(super) fn snr_banda(v: &[f64], _f: f64, fs: f64) -> f64 {
        let n = 16384usize;
        let (mut senal, mut ruido) = (0.0, 0.0);
        let trozos = (v.len() / n).min(5);
        let tope = (20_000.0 / fs * n as f64) as usize;
        for t in 0..trozos {
            let x = &v[t * n..(t + 1) * n];
            for k in 2..=tope {
                let w = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &a) in x.iter().enumerate() {
                    re += a * (w * i as f64).cos();
                    im += a * (w * i as f64).sin();
                }
                if k == 93 {
                    senal += re * re + im * im;
                } else {
                    ruido += re * re + im * im;
                }
            }
        }
        10.0 * (senal / ruido).log10()
    }

    pub(super) fn seno(n: usize, f: f64, fs: f64, a: f64) -> Vec<f64> {
        (0..n).map(|i| a * (2.0 * std::f64::consts::PI * f * i as f64 / fs).sin()).collect()
    }

    #[test]
    fn calidad_y_nivel_en_dsd64_a_dsd512() {
        for (fs_dsd, minimo) in [(2_822_400u32, 110.0), (5_644_800, 125.0), (11_289_600, 135.0), (22_579_200, 135.0)] {
            let fs = frecuencia_pcm(fs_dsd) as f64;
            // −1 dBFS: lo más fuerte que deja pasar el preamp automático.
            let x = seno(120_000, f_prueba(fs), fs, 0.891);
            let t = std::time::Instant::now();
            let (v, r) = ida_y_vuelta(&x, fs_dsd);
            eprintln!("{}: {:.2} s de audio en {:.3} s (ida y vuelta, mono)", crate::audio::dsd::nombre(fs_dsd), x.len() as f64 / fs, t.elapsed().as_secs_f64());
            assert_eq!(r.reinicios, 0, "inestable en {fs_dsd}");
            assert_eq!(r.recortadas, 0);
            let cola = &v[20_000..];
            let pico = cola.iter().fold(0.0f64, |m, a| m.max(a.abs()));
            assert!((pico - 0.891).abs() < 0.01, "{fs_dsd}: nivel {pico}");
            let snr = snr_banda(cola, 0.0, fs);
            eprintln!("{}: SNR+D en banda {snr:.1} dB", crate::audio::dsd::nombre(fs_dsd));
            assert!(snr > minimo, "{fs_dsd}: {snr:.1} dB");
        }
    }

    /// A 0 dBFS (modulación del 50 %) y con la entrada pasada de rosca
    /// (recortada a 0 dBFS: casi cuadrada) el modulador sigue estable a
    /// todas las frecuencias y en todos los canales. Con H∞ = 1.5 fallaba
    /// en DSD128 y DSD512; 1.45 ya aguanta, 1.4 deja margen.
    #[test]
    fn estable_al_limite_y_con_sobrecarga() {
        for fs_dsd in [2_822_400u32, 5_644_800, 11_289_600, 22_579_200, 3_072_000] {
            let fs = frecuencia_pcm(fs_dsd);
            let mut x = Vec::new();
            for f in [60.0, 1000.0, 5000.0, 10_000.0, 15_000.0, 19_000.0] {
                x.extend(seno(8_000, f, fs as f64, 1.0));
                x.extend(seno(8_000, f, fs as f64, 4.0));
            }
            let pcm: Vec<f64> = x.iter().flat_map(|&v| [v, -v, v * 0.99]).collect();
            let mut r = Remodulador::new(fs, fs_dsd, 3).unwrap();
            let mut w = Vec::new();
            r.procesar(&pcm, &mut w);
            assert_eq!(r.reinicios, 0, "{fs_dsd}");
            assert!(r.recortadas > 0);
        }
        // Y lo que sale no pasa de la escala: un seno pasado de rosca vuelve
        // como mucho a 0 dBFS (más la sobreoscilación de los filtros).
        let fs = frecuencia_pcm(2_822_400) as f64;
        let mut x = seno(60_000, 60.0, fs, 1.0);
        x.extend(seno(60_000, 15_000.0, fs, 4.0));
        let (v, _) = ida_y_vuelta(&x, 2_822_400);
        let pico = v.iter().fold(0.0f64, |m, a| m.max(a.abs()));
        assert!(pico < 1.3, "{pico}");
    }

    #[test]
    fn palabras_por_frame() {
        let mut r = Remodulador::new(176_400, 5_644_800, 2).unwrap();
        let mut w = Vec::new();
        r.procesar(&[0.1; 20], &mut w);
        assert_eq!(w.len(), 10 * 2 * 2);
        assert_eq!(r.frecuencia_dop(), 352_800);
        assert!(Remodulador::new(176_400, 3_072_000, 2).is_err());
    }
}

