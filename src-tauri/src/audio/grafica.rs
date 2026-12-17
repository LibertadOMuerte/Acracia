//! Curva de ecualización gráfica (perfiles `GraphicEQ` de Equalizer APO,
//! Wavelet, AutoEq…): una lista de puntos frecuencia → ganancia que se
//! aplica con un FIR de **fase mínima** diseñado en 64 bits.
//!
//! Por qué FIR y no biquads: una curva de 50 a 130 puntos no se puede
//! representar con unos pocos filtros de segundo orden sin aproximarla. El
//! FIR reproduce la curva interpolada con error de centésimas de dB en toda
//! la banda de audio.
//!
//! Por qué fase mínima: es la respuesta que tendría un ecualizador
//! analógico (o el PEQ de biquads) con esa magnitud. No tiene pre-eco ni
//! latencia; un FIR de fase lineal de la misma resolución en graves
//! retrasaría la señal decenas de milisegundos y produciría pre-eco en los
//! realces de graves.
//!
//! Diseño (método homomórfico, cepstro real):
//!
//! 1. La curva se interpola en frecuencia logarítmica. Los perfiles
//!    `GraphicEQ: f g; …` (APO, Wavelet, AutoEq) se definen con rectas entre
//!    puntos, como los interpreta Equalizer APO; el resto, con un spline
//!    cúbico monótono (PCHIP): suave, sin oscilaciones entre puntos y sin
//!    rebasar los valores del perfil. Por debajo del primer punto y por
//!    encima del último se mantiene el valor del extremo (como APO).
//! 2. `ln|H|` se muestrea en una rejilla de `M` puntos (≥ 8 veces la
//!    longitud del filtro, para que el cepstro no se solape), se pasa al
//!    cepstro, se pliega a la parte causal y se vuelve con `exp`.
//! 3. La respuesta se recorta a `N` coeficientes con una media ventana de
//!    Hann en la cola, que ya tiene energía despreciable.
//!
//! La convolución no añade latencia: los primeros 64 coeficientes se aplican
//! en el dominio del tiempo y el resto con particiones en frecuencia de
//! tamaño creciente (64, 512, 4096…, Gardner 1995), así que las posiciones
//! de muestra y la verificación de entrega no cambian.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use super::cache_disenos::CacheDisenos;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use super::{DB_AMPLITUD, DB_POTENCIA};

pub const PUNTOS_MAX: usize = 2048;
const GANANCIA_MAX: f64 = 30.0;

/// Duración del FIR. Con fase mínima la energía se concentra al principio;
/// 0.37 s dejan una resolución de ~2.7 Hz, de sobra para cualquier detalle
/// de un perfil a partir de 10 Hz (las pruebas lo comprueban).
const DURACION_S: f64 = 0.37;
/// Primer tramo, en el dominio del tiempo. Cada nivel siguiente usa
/// bloques 8 veces mayores.
const BLOQUE_DIRECTO: usize = 64;
const FACTOR_NIVEL: usize = 8;
/// Frecuencias de los puntos de una curva.
const FRECUENCIA_MIN_PUNTO: f64 = 1.0;
const FRECUENCIA_MAX_PUNTO: f64 = 200_000.0;
/// Frecuencia mínima al pasar a escala logarítmica (evita ln(0)).
const FRECUENCIA_MIN_LOG: f64 = 1e-9;
/// PCHIP: en los extremos, la derivada no pasa de 3 veces la pendiente
/// (Fritsch-Carlson) si esta cambia de signo.
const LIMITE_PCHIP: f64 = 3.0;
/// Longitud mínima del FIR.
const LONGITUD_MIN: usize = 1024;
/// La rejilla del diseño es 8 veces el FIR, y como mínimo 2¹⁶ puntos.
const REJILLA_FACTOR: usize = 8;
const REJILLA_MIN: usize = 1 << 16;
/// El último octavo del FIR se apaga con media ventana de Hann.
const FRACCION_COLA: usize = 8;
/// Potencia mínima al pasar a dB (evita log(0)).
const POTENCIA_MIN: f64 = 1e-300;
/// FIR de curvas que se guardan (la interfaz y el motor piden el mismo).
const MAX_DISENOS: usize = 6;

fn verdadero() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grafica {
    /// Nombre del perfil (archivo de origen), solo informativo.
    #[serde(default)]
    pub nombre: String,
    /// Pares (frecuencia en Hz, ganancia en dB), ordenados por frecuencia.
    pub puntos: Vec<[f64; 2]>,
    #[serde(default = "verdadero")]
    pub activa: bool,
    #[serde(default)]
    pub interpolacion: Interpolacion,
}

/// Cómo se une un punto de la curva con el siguiente (en frecuencia
/// logarítmica).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolacion {
    /// Spline cúbico monótono (PCHIP).
    #[default]
    Suave,
    /// Rectas, como `GraphicEQ:` en Equalizer APO.
    Lineal,
}

impl Grafica {
    pub fn saneada(mut self) -> Self {
        self.puntos.retain(|p| p[0].is_finite() && p[1].is_finite() && p[0] > 0.0);
        for p in &mut self.puntos {
            p[0] = p[0].clamp(FRECUENCIA_MIN_PUNTO, FRECUENCIA_MAX_PUNTO);
            p[1] = p[1].clamp(-GANANCIA_MAX, GANANCIA_MAX);
        }
        self.puntos.sort_by(|a, b| a[0].total_cmp(&b[0]));
        // Frecuencias repetidas: se queda el último valor.
        let mut limpios: Vec<[f64; 2]> = Vec::with_capacity(self.puntos.len());
        for p in self.puntos {
            match limpios.last_mut() {
                Some(u) if u[0] == p[0] => *u = p,
                _ => limpios.push(p),
            }
        }
        limpios.truncate(PUNTOS_MAX);
        self.puntos = limpios;
        self
    }

    /// ¿No cambia la señal? (curva apagada o toda en 0 dB)
    pub fn plana(&self) -> bool {
        !self.activa || self.puntos.iter().all(|p| p[1] == 0.0)
    }

    pub fn curva(&self) -> Curva {
        Curva::con(&self.puntos, self.interpolacion)
    }

    fn clave(&self, fs: f64) -> u64 {
        let mut h = DefaultHasher::new();
        fs.to_bits().hash(&mut h);
        self.interpolacion.hash(&mut h);
        for p in &self.puntos {
            p[0].to_bits().hash(&mut h);
            p[1].to_bits().hash(&mut h);
        }
        h.finish()
    }

    /// FIR para `fs`, del caché si ya se diseñó (la interfaz y el motor
    /// piden el mismo).
    pub fn fir(&self, fs: f64) -> Arc<Fir> {
        static CACHE: CacheDisenos<u64, Fir> = CacheDisenos::nueva(MAX_DISENOS);
        CACHE.obtener(self.clave(fs), || Fir::disenar(&self.curva(), fs))
    }
}

/// Interpolación de la ganancia en `ln f`: PCHIP (Fritsch–Carlson) o
/// rectas.
#[derive(Debug, Clone)]
pub struct Curva {
    x: Vec<f64>,
    y: Vec<f64>,
    d: Vec<f64>,
    lineal: bool,
}

impl Curva {
    pub fn con(puntos: &[[f64; 2]], interpolacion: Interpolacion) -> Self {
        let mut c = Curva::new(puntos);
        c.lineal = interpolacion == Interpolacion::Lineal;
        c
    }

    pub fn new(puntos: &[[f64; 2]]) -> Self {
        let x: Vec<f64> = puntos.iter().map(|p| p[0].ln()).collect();
        let y: Vec<f64> = puntos.iter().map(|p| p[1]).collect();
        let n = x.len();
        let mut d = vec![0.0; n];
        if n >= 2 {
            let h: Vec<f64> = (0..n - 1).map(|i| x[i + 1] - x[i]).collect();
            let s: Vec<f64> = (0..n - 1).map(|i| (y[i + 1] - y[i]) / h[i]).collect();
            for i in 1..n - 1 {
                if s[i - 1] * s[i] > 0.0 {
                    let w1 = 2.0 * h[i] + h[i - 1];
                    let w2 = h[i] + 2.0 * h[i - 1];
                    d[i] = (w1 + w2) / (w1 / s[i - 1] + w2 / s[i]);
                }
            }
            // Extremos: derivada de tres puntos con la misma protección.
            let extremo = |h0: f64, h1: f64, s0: f64, s1: f64| {
                let v = ((2.0 * h0 + h1) * s0 - h0 * s1) / (h0 + h1);
                if v * s0 <= 0.0 {
                    0.0
                } else if s0 * s1 <= 0.0 && v.abs() > LIMITE_PCHIP * s0.abs() {
                    LIMITE_PCHIP * s0
                } else {
                    v
                }
            };
            if n == 2 {
                d[0] = s[0];
                d[1] = s[0];
            } else {
                d[0] = extremo(h[0], h[1], s[0], s[1]);
                d[n - 1] = extremo(h[n - 2], h[n - 3], s[n - 2], s[n - 3]);
            }
        }
        Curva { x, y, d, lineal: false }
    }

    /// Ganancia en dB en `f` Hz.
    pub fn db(&self, f: f64) -> f64 {
        let n = self.x.len();
        if n == 0 {
            return 0.0;
        }
        let x = f.max(FRECUENCIA_MIN_LOG).ln();
        if x <= self.x[0] {
            return self.y[0];
        }
        if x >= self.x[n - 1] {
            return self.y[n - 1];
        }
        let i = self.x.partition_point(|&v| v <= x) - 1;
        let h = self.x[i + 1] - self.x[i];
        let t = (x - self.x[i]) / h;
        if self.lineal {
            return self.y[i] + t * (self.y[i + 1] - self.y[i]);
        }
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * self.y[i]
            + (t3 - 2.0 * t2 + t) * h * self.d[i]
            + (-2.0 * t3 + 3.0 * t2) * self.y[i + 1]
            + (t3 - t2) * h * self.d[i + 1]
    }
}

/// Longitud del FIR para una frecuencia de muestreo (potencia de 2).
pub fn longitud(fs: f64) -> usize {
    ((fs * DURACION_S).ceil() as usize).next_power_of_two().max(LONGITUD_MIN)
}

/// Un FIR ya diseñado y su respuesta real.
pub struct Fir {
    pub fs: f64,
    pub coeficientes: Vec<f64>,
    /// |H| real del FIR recortado, en dB, en `k·fs/m` para k = 0..=m/2.
    respuesta_db: Vec<f64>,
    m: usize,
}

impl Fir {
    pub fn disenar(curva: &Curva, fs: f64) -> Fir {
        let n = longitud(fs);
        let m = (REJILLA_FACTOR * n).max(REJILLA_MIN);
        let mut planificador = RealFftPlanner::<f64>::new();
        let directa = planificador.plan_fft_forward(m);
        let inversa = planificador.plan_fft_inverse(m);
        let bins = m / 2 + 1;
        let ln10_20 = std::f64::consts::LN_10 / DB_AMPLITUD;

        // ln|H| en la rejilla lineal.
        let mut espectro: Vec<Complex<f64>> =
            (0..bins).map(|k| Complex::new(curva.db(k as f64 * fs / m as f64) * ln10_20, 0.0)).collect();
        // Cepstro real (par).
        let mut cepstro = vec![0.0; m];
        inversa.process(&mut espectro, &mut cepstro).expect("FFT inversa");
        let escala = 1.0 / m as f64;
        // Plegado a la parte causal: c[0], 2c[n], c[m/2], 0.
        for (i, c) in cepstro.iter_mut().enumerate() {
            *c *= escala
                * match i {
                    0 => 1.0,
                    i if i < m / 2 => 2.0,
                    i if i == m / 2 => 1.0,
                    _ => 0.0,
                };
        }
        directa.process(&mut cepstro, &mut espectro).expect("FFT directa");
        for z in espectro.iter_mut() {
            *z = z.exp();
        }
        // Las componentes de continua y Nyquist del espectro de una señal
        // real deben ser reales.
        espectro[0].im = 0.0;
        espectro[bins - 1].im = 0.0;
        let mut h = vec![0.0; m];
        inversa.process(&mut espectro, &mut h).expect("FFT inversa");
        h.truncate(n);
        for v in h.iter_mut() {
            *v *= escala;
        }
        // Media ventana de Hann en el último octavo.
        let cola = n / FRACCION_COLA;
        for i in 0..cola {
            let t = (i as f64 + 0.5) / cola as f64;
            h[n - cola + i] *= 0.5 * (1.0 + (std::f64::consts::PI * t).cos());
        }

        // Respuesta real del FIR recortado.
        let mut relleno = h.clone();
        relleno.resize(m, 0.0);
        directa.process(&mut relleno, &mut espectro).expect("FFT directa");
        let respuesta_db = espectro.iter().map(|z| DB_POTENCIA * z.norm_sqr().max(POTENCIA_MIN).log10()).collect();
        Fir { fs, coeficientes: h, respuesta_db, m }
    }

    /// Ganancia real del FIR en `f` Hz, en dB.
    pub fn db(&self, f: f64) -> f64 {
        let pos = (f.max(0.0) * self.m as f64 / self.fs).min((self.m / 2) as f64);
        let i = (pos.floor() as usize).min(self.m / 2 - 1);
        let t = pos - i as f64;
        self.respuesta_db[i] * (1.0 - t) + self.respuesta_db[i + 1] * t
    }
}

/// Un nivel de la convolución por particiones: bloques de `b` muestras que
/// cubren los coeficientes `[b, b + b·particiones)`.
struct Nivel {
    b: usize,
    /// Espectros de las particiones (b + 1 bins cada uno, ya escalados).
    particiones: Arc<Vec<Vec<Complex<f64>>>>,
    directa: Arc<dyn RealToComplex<f64>>,
    inversa: Arc<dyn ComplexToReal<f64>>,
}

struct EstadoNivel {
    /// Bloque anterior + bloque en curso (2b).
    entrada: Vec<f64>,
    /// Línea de retardo en frecuencia: un espectro por partición.
    fdl: Vec<Vec<Complex<f64>>>,
    pos_fdl: usize,
    /// Salida de la parte de este nivel para el bloque en curso.
    salida: Vec<f64>,
    tmp: Vec<f64>,
    acum: Vec<Complex<f64>>,
    scratch_d: Vec<Complex<f64>>,
    scratch_i: Vec<Complex<f64>>,
}

struct Canal {
    /// Historia del tramo directo, duplicada para leerla contigua.
    historia: Vec<f64>,
    pos: usize,
    niveles: Vec<EstadoNivel>,
}

/// Convolución sin latencia de un FIR sobre muestras intercaladas.
pub struct Convolucion {
    pub fir: Arc<Fir>,
    /// Coeficientes del tramo directo, invertidos.
    directo: Vec<f64>,
    niveles: Vec<Nivel>,
    canales: Vec<Canal>,
    /// Muestras procesadas dentro del bloque más pequeño.
    fase: usize,
}

impl Convolucion {
    pub fn new(fir: Arc<Fir>, canales: usize) -> Self {
        let h = &fir.coeficientes;
        let n = h.len();
        let d = BLOQUE_DIRECTO.min(n);
        let directo: Vec<f64> = h[..d].iter().rev().copied().collect();
        let mut planificador = RealFftPlanner::<f64>::new();
        let mut niveles = Vec::new();
        let mut b = BLOQUE_DIRECTO;
        while b < n {
            let fin = (b * FACTOR_NIVEL).min(n);
            let directa = planificador.plan_fft_forward(2 * b);
            let inversa = planificador.plan_fft_inverse(2 * b);
            let escala = 1.0 / (2 * b) as f64;
            let mut particiones = Vec::new();
            let mut inicio = b;
            while inicio < fin {
                let mut x = vec![0.0; 2 * b];
                for (i, v) in h[inicio..(inicio + b).min(fin)].iter().enumerate() {
                    x[i] = v * escala;
                }
                let mut z = directa.make_output_vec();
                directa.process(&mut x, &mut z).expect("FFT");
                particiones.push(z);
                inicio += b;
            }
            niveles.push(Nivel { b, particiones: Arc::new(particiones), directa, inversa });
            b *= FACTOR_NIVEL;
        }
        let canales = (0..canales.max(1))
            .map(|_| Canal {
                historia: vec![0.0; 2 * d],
                pos: 0,
                niveles: niveles
                    .iter()
                    .map(|nv| EstadoNivel {
                        entrada: vec![0.0; 2 * nv.b],
                        fdl: vec![vec![Complex::new(0.0, 0.0); nv.b + 1]; nv.particiones.len()],
                        pos_fdl: 0,
                        salida: vec![0.0; nv.b],
                        tmp: vec![0.0; 2 * nv.b],
                        acum: vec![Complex::new(0.0, 0.0); nv.b + 1],
                        scratch_d: nv.directa.make_scratch_vec(),
                        scratch_i: nv.inversa.make_scratch_vec(),
                    })
                    .collect(),
            })
            .collect();
        Convolucion { fir, directo, niveles, canales, fase: 0 }
    }

    pub fn canales(&self) -> usize {
        self.canales.len()
    }

    /// Olvida la historia (búsqueda, salto de pista).
    pub fn reiniciar(&mut self) {
        for c in &mut self.canales {
            c.historia.fill(0.0);
            c.pos = 0;
            for e in &mut c.niveles {
                e.entrada.fill(0.0);
                for z in &mut e.fdl {
                    z.fill(Complex::new(0.0, 0.0));
                }
                e.salida.fill(0.0);
            }
        }
        self.fase = 0;
    }

    /// Filtra `muestras` intercaladas en el sitio.
    pub fn procesar(&mut self, muestras: &mut [f64]) {
        let nc = self.canales.len();
        let d = self.directo.len();
        for frame in muestras.chunks_mut(nc) {
            let fase = self.fase;
            for (c, m) in frame.iter_mut().enumerate() {
                let canal = &mut self.canales[c];
                let x = *m;
                canal.historia[canal.pos] = x;
                canal.historia[canal.pos + d] = x;
                let ventana = &canal.historia[canal.pos + 1..canal.pos + 1 + d];
                let mut y = 0.0;
                for (a, b) in ventana.iter().zip(&self.directo) {
                    y += a * b;
                }
                canal.pos = if canal.pos + 1 == d { 0 } else { canal.pos + 1 };
                for (nv, e) in self.niveles.iter().zip(canal.niveles.iter_mut()) {
                    let j = fase % nv.b;
                    y += e.salida[j];
                    e.entrada[nv.b + j] = x;
                    if j + 1 == nv.b {
                        bloque(nv, e);
                    }
                }
                *m = y;
            }
            self.fase = (fase + 1) % self.niveles.last().map_or(1, |n| n.b);
        }
    }
}

/// Fin de un bloque de un nivel: espectro de [anterior, actual], suma de
/// productos con la línea de retardo y salida para el bloque siguiente.
fn bloque(nv: &Nivel, e: &mut EstadoNivel) {
    let b = nv.b;
    let p = nv.particiones.len();
    e.tmp.copy_from_slice(&e.entrada);
    e.pos_fdl = if e.pos_fdl == 0 { p - 1 } else { e.pos_fdl - 1 };
    nv.directa.process_with_scratch(&mut e.tmp, &mut e.fdl[e.pos_fdl], &mut e.scratch_d).expect("FFT");
    e.acum.fill(Complex::new(0.0, 0.0));
    for (i, h) in nv.particiones.iter().enumerate() {
        let x = &e.fdl[(e.pos_fdl + i) % p];
        for ((a, xv), hv) in e.acum.iter_mut().zip(x).zip(h) {
            *a += xv * hv;
        }
    }
    e.acum[0].im = 0.0;
    e.acum[b].im = 0.0;
    nv.inversa.process_with_scratch(&mut e.acum, &mut e.tmp, &mut e.scratch_i).expect("FFT");
    e.salida.copy_from_slice(&e.tmp[b..]);
    e.entrada.copy_within(b.., 0);
}

#[cfg(test)]
pub(super) mod pruebas {
    use super::*;

    /// Perfil de ejemplo con forma de Wavelet/AutoEq (extremos fuertes en
    /// graves y agudos).
    pub fn ejemplo() -> Grafica {
        let puntos = [
            (20.0, 13.83), (26.0, 11.33), (32.0, 9.32), (40.0, 7.27), (50.0, 5.62), (63.0, 4.12), (78.0, 1.55),
            (97.0, -1.26), (121.0, -3.63), (151.0, -5.43), (199.0, -6.9), (309.0, -7.79), (506.0, -7.3),
            (784.0, -6.66), (1216.0, -7.41), (1514.0, -6.5), (1991.0, -3.79), (2921.0, -2.35), (4287.0, -1.17),
            (5052.0, -1.29), (5337.0, -1.81), (5955.0, 0.04), (7018.0, 4.84), (9749.0, 7.08), (12821.0, 5.51),
            (15961.0, 3.53), (17809.0, 1.56), (19871.0, -0.69),
        ];
        Grafica { nombre: "prueba".into(), puntos: puntos.iter().map(|&(f, g)| [f, g]).collect(), activa: true, interpolacion: Default::default() }
    }

    #[test]
    fn pchip_pasa_por_los_puntos_y_no_rebasa() {
        let g = ejemplo();
        let c = g.curva();
        for p in &g.puntos {
            assert!((c.db(p[0]) - p[1]).abs() < 1e-9);
        }
        for w in g.puntos.windows(2) {
            let (lo, hi) = (w[0][1].min(w[1][1]), w[0][1].max(w[1][1]));
            for i in 1..20 {
                let f = w[0][0] * (w[1][0] / w[0][0]).powf(i as f64 / 20.0);
                let v = c.db(f);
                assert!(v >= lo - 1e-9 && v <= hi + 1e-9, "{f}: {v} fuera de [{lo}, {hi}]");
            }
        }
        assert_eq!(c.db(5.0), 13.83);
        assert_eq!(c.db(22_000.0), -0.69);
    }

    #[test]
    fn el_fir_sigue_la_curva() {
        let g = ejemplo();
        let c = g.curva();
        for fs in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let fir = Fir::disenar(&c, fs);
            let hasta = 20_000.0f64.min(0.49 * fs);
            let (mut peor, mut peor_codo): (f64, f64) = (0.0, 0.0);
            for i in 0..=2000 {
                let f = 10.0 * (hasta / 10.0f64).powf(i as f64 / 2000.0);
                let e = (fir.db(f) - c.db(f)).abs();
                // Junto al primer punto la curva pasa de bajar 14 dB/oct a
                // quedarse plana de golpe (así la extiende APO): esa esquina
                // es lo único que la resolución finita redondea.
                if (f / 20.0).ln().abs() < 0.1 {
                    peor_codo = peor_codo.max(e);
                } else {
                    peor = peor.max(e);
                }
            }
            assert!(peor < 0.02, "{fs} Hz: error {peor} dB");
            assert!(peor_codo < 0.08, "{fs} Hz: error en el codo {peor_codo} dB");
        }
    }

    #[test]
    fn el_fir_es_de_fase_minima() {
        // Energía acumulada: la de fase mínima es la que más energía tiene
        // al principio; en 5 ms ya está casi toda.
        let fir = Fir::disenar(&ejemplo().curva(), 48_000.0);
        let h = &fir.coeficientes;
        let total: f64 = h.iter().map(|v| v * v).sum();
        let inicio: f64 = h[..240].iter().map(|v| v * v).sum();
        assert!(inicio / total > 0.99, "{}", inicio / total);
    }

    /// La convolución por particiones da lo mismo que la directa, en
    /// trozos de cualquier tamaño y sin latencia.
    #[test]
    fn convolucion_igual_a_la_directa() {
        let mut h: Vec<f64> = (0..5000).map(|i| ((i * 7919 % 1013) as f64 / 1013.0 - 0.5) * (-(i as f64) / 900.0).exp()).collect();
        h[0] = 1.0;
        let fir = Arc::new(Fir { fs: 48_000.0, coeficientes: h.clone(), respuesta_db: vec![0.0; 3], m: 4 });
        let mut conv = Convolucion::new(fir, 2);
        let n = 20_000;
        let x: Vec<f64> = (0..2 * n).map(|i| ((i * 104_729 % 2003) as f64 / 1001.0) - 1.0).collect();
        let mut y = x.clone();
        let mut i = 0;
        for (k, t) in [1usize, 7, 64, 63, 500, 4096, 3, 9000].iter().cycle().enumerate() {
            if i >= n || k > 1000 {
                break;
            }
            let fin = (i + t).min(n);
            conv.procesar(&mut y[2 * i..2 * fin]);
            i = fin;
        }
        for c in 0..2 {
            for t in (0..n).step_by(37) {
                let mut esperado = 0.0;
                for (j, hv) in h.iter().enumerate().take(t + 1) {
                    esperado += hv * x[2 * (t - j) + c];
                }
                assert!((y[2 * t + c] - esperado).abs() < 1e-10, "canal {c}, muestra {t}: {} vs {esperado}", y[2 * t + c]);
            }
        }
    }

    #[test]
    fn respuesta_medida_del_fir_en_marcha() {
        // Impulso por la convolución completa a 44.1 kHz.
        let fir = ejemplo().fir(44_100.0);
        let mut conv = Convolucion::new(fir.clone(), 1);
        let mut x = vec![0.0; fir.coeficientes.len() + 100];
        x[0] = 1.0;
        conv.procesar(&mut x);
        for (a, b) in x.iter().zip(&fir.coeficientes) {
            assert!((a - b).abs() < 1e-12);
        }
    }
}
