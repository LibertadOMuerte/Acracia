//! Huella de un códec con pérdida: la rejilla de su transformada.
//!
//! MP3, AAC y Vorbis guardan coeficientes de una transformada por bloques, y al
//! cuantizarlos muchos quedan en cero exacto. Esos ceros sobreviven a la
//! decodificación: si el audio se vuelve a analizar con la misma transformada,
//! la misma ventana y en la misma posición (su rejilla), reaparecen como huecos
//! hondos; en cualquier otra posición se emborronan. La música de verdad no
//! tiene posición preferida y su curva de huecos es plana.
//!
//! La medida es la razón entre los huecos en la mejor posición y la mediana en
//! posiciones ajenas: ≈ 1 en un original, varias veces más en lo que pasó por
//! el códec. Es el «decodificador inverso» de Herre y Schug (AES 109, 2000),
//! como lo usa y calibra FLAC Detective.
//!
//! - MP3 (capa III): banco polifásico de 32 subbandas y MDCT de 18 líneas por
//!   subbanda (gránulos de 576), con la inversión de frecuencia y las mariposas
//!   antialias del codificador (ISO/IEC 11172-3).
//! - AAC y Vorbis: MDCT de 2048 muestras con la ventana KBD (α = 4) de AAC o la
//!   de Vorbis.
//!
//! Para no tardar, la rejilla se busca en dos pasadas: un tanteo con pocos
//! bloques en todas las posiciones y una medida fina en las mejores y en otras
//! de referencia.

use std::f64::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Constantes
// ---------------------------------------------------------------------------

// Huecos
/// Una línea es hueco si su potencia queda tanto por debajo de la media de sus
/// vecinas.
const PROFUNDIDAD_HUECO_DB: f64 = 40.0;
/// Vecinas a cada lado que dan esa media.
const VECINAS_HUECO: usize = 8;
/// Parte mínima de líneas con señal para que una lectura valga: en silencio
/// no hay huecos que buscar.
const FRACCION_UTIL_MIN: f64 = 0.1;
/// Decibelios de potencia.
const DB_POTENCIA: f64 = 10.0;

// Búsqueda
/// Mejores posiciones del tanteo que se miden con detalle.
const CANDIDATAS: usize = 6;
/// Posiciones de referencia (ajenas a la rejilla) que dan la mediana.
const REFERENCIAS: usize = 24;
/// Si en el tanteo la mejor posición no destaca al menos esto sobre la
/// mediana, no hay rejilla que afinar: se da la razón del tanteo.
const RAZON_TANTEO_MIN: f64 = 1.25;

// MP3 (capa III)
const SUBBANDAS: usize = 32;
const LINEAS_SUBBANDA: usize = 18;
const GRANULO: usize = SUBBANDAS * LINEAS_SUBBANDA;
/// Muestras de subbanda que lee la MDCT de un gránulo: las 18 de antes y las suyas.
const MDCT_SUBBANDA: usize = 2 * LINEAS_SUBBANDA;
/// Coeficientes del banco polifásico y bloques de 64 en que se suman.
const TAPS_POLIFASE: usize = 512;
const BLOQUE_POLIFASE: usize = 2 * SUBBANDAS;
const BLOQUES_POLIFASE: usize = TAPS_POLIFASE / BLOQUE_POLIFASE;
/// Desfase de la matriz de cosenos del banco: cos((2k + 1)(i − 16)π/64).
const DESFASE_POLIFASE: f64 = 16.0;
/// Media ventana del banco polifásico, D[i] × 2¹⁶ (ISO/IEC 11172-3, tabla B.3).
/// La otra mitad es la misma con el signo cambiado, salvo en los múltiplos de
/// 64; la de análisis es C[i] = D[i] / 32.
const VENTANA_MPEG: [i32; TAPS_POLIFASE / 2 + 1] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3,
    -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11,
    -13, -14, -16, -17, -19, -21, -24, -26, -29, -31, -35, -38,
    -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97,
    -104, -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183,
    -190, -196, -202, -208, 213, 218, 222, 225, 227, 228, 228, 227,
    224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106, 83,
    57, 29, -2, -36, -72, -111, -153, -197, -244, -294, -347, -401,
    -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210,
    -1283, -1356, -1428, -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962,
    -2001, -2032, -2057, -2075, -2085, -2087, -2080, -2063, 2037, 2000, 1952, 1893,
    1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185,
    -45, -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351,
    -3705, -4063, -4425, -4788, -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597,
    -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585, -9727, -9838, -9916, -9959,
    -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134,
    6574, 5959, 5288, 4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300,
    -4533, -5818, -7154, -8540, -9975, -11455, -12980, -14548, -16155, -17799, -19478, -21189,
    -22929, -24694, -26482, -28289, -30112, -31947, -33791, -35640, -37489, -39336, -41176, -43006,
    -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333, -59838, -61289, -62684,
    -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835, -73415, -73908,
    -74313, -74630, -74856, -74992, 75038,
];
const ESCALA_VENTANA_MPEG: f64 = 65_536.0;
const DIVISOR_ANALISIS: f64 = 32.0;
/// Mariposas antialias entre subbandas vecinas (tabla B.9 de la norma).
const COEF_ALIAS: [f64; 8] = [-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037];
/// Fases polifásicas de referencia: lejos de la mejor, el banco no casa.
const SALTOS_FASE_REFERENCIA: [usize; 2] = [11, 21];
const GRANULOS_TANTEO: usize = 6;
const GRANULOS_FINOS: usize = 64;
/// Por debajo de tantos gránulos finos la lectura no vale.
const GRANULOS_MIN: usize = 24;

// AAC y Vorbis
const MUESTRAS_MDCT: usize = 2048;
pub(super) const LINEAS_MDCT: usize = MUESTRAS_MDCT / 2;
const ALFA_KBD: f64 = 4.0;
const TRAMAS_TANTEO: usize = 3;
const TRAMAS_FINAS: usize = 40;
const TRAMAS_MIN: usize = 16;
/// Términos y precisión de la serie de la función de Bessel I₀ (ventana KBD).
const TERMINOS_BESSEL: usize = 64;
const PRECISION_BESSEL: f64 = 1e-17;

// ---------------------------------------------------------------------------
// Resultado
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    Mp3,
    Aac,
    Vorbis,
}

impl Codec {
    pub const TODOS: [Codec; 3] = [Codec::Mp3, Codec::Aac, Codec::Vorbis];
}

/// Razón de la rejilla de cada códec en un trozo (`None`: sin señal bastante).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Lectura {
    pub mp3: Option<f64>,
    pub aac: Option<f64>,
    pub vorbis: Option<f64>,
}

impl Lectura {
    pub fn razon(&self, codec: Codec) -> Option<f64> {
        match codec {
            Codec::Mp3 => self.mp3,
            Codec::Aac => self.aac,
            Codec::Vorbis => self.vorbis,
        }
    }

    /// Lo más que muestran dos lecturas: basta con que la rejilla se vea en un
    /// trozo (en un pasaje muy denso, un MP3 a 320 kb/s apenas deja ceros).
    pub fn mayor(self, otra: Lectura) -> Lectura {
        let mayor = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, None) | (None, x) => x,
        };
        Lectura { mp3: mayor(self.mp3, otra.mp3), aac: mayor(self.aac, otra.aac), vorbis: mayor(self.vorbis, otra.vorbis) }
    }
}

/// Muestras seguidas que necesita un trozo para que se midan todas las rejillas.
pub fn muestras_necesarias() -> usize {
    let mp3 = TAPS_POLIFASE + SUBBANDAS * pasos_mp3(GRANULOS_MIN);
    let mdct = LINEAS_MDCT + LINEAS_MDCT * (TRAMAS_MIN - 1) + MUESTRAS_MDCT;
    mp3.max(mdct)
}

// ---------------------------------------------------------------------------
// Huecos
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
struct Cuenta {
    huecos: u32,
    utiles: u32,
    lineas: u32,
}

impl Cuenta {
    fn sumar(&mut self, otra: Cuenta) {
        self.huecos += otra.huecos;
        self.utiles += otra.utiles;
        self.lineas += otra.lineas;
    }

    /// Parte de huecos entre las líneas con señal (con un hueco y una línea de
    /// más, para que cero entre cero no rompa la razón).
    fn fraccion(&self) -> f64 {
        (self.huecos as f64 + 1.0) / (self.utiles as f64 + 1.0)
    }
}

/// Cuenta los huecos de un espectro de potencias. `sumas` es memoria de
/// trabajo (la suma de cada línea con sus vecinas).
fn contar_huecos(potencias: &[f32], sumas: &mut Vec<f32>) -> Cuenta {
    let n = potencias.len();
    let ancho = 2 * VECINAS_HUECO + 1;
    let umbral = 10f32.powf(-(PROFUNDIDAD_HUECO_DB / DB_POTENCIA) as f32);
    let mut cuenta = Cuenta { lineas: n as u32, ..Cuenta::default() };
    // p < media · umbral  ⇔  p · ancho < suma · umbral (y con suma 0 no hay hueco).
    let mut juzgar = |p: f32, suma: f32, ancho: usize| {
        cuenta.utiles += (suma > 0.0) as u32;
        cuenta.huecos += (p * (ancho as f32) < suma * umbral) as u32;
    };
    if n <= ancho {
        let suma: f32 = potencias.iter().sum();
        potencias.iter().for_each(|&p| juzgar(p, suma, n));
        return cuenta;
    }
    // Bordes: ventanas recortadas.
    for i in (0..VECINAS_HUECO).chain(n - VECINAS_HUECO..n) {
        let (desde, hasta) = (i.saturating_sub(VECINAS_HUECO), (i + VECINAS_HUECO + 1).min(n));
        juzgar(potencias[i], potencias[desde..hasta].iter().sum(), hasta - desde);
    }
    // Interior: suma de 17 en caja, sin restas (nada que se cancele).
    let interior = n - 2 * VECINAS_HUECO;
    sumas.clear();
    sumas.resize(interior, 0.0);
    for j in 0..ancho {
        for (s, &p) in sumas.iter_mut().zip(&potencias[j..j + interior]) {
            *s += p;
        }
    }
    let centro = &potencias[VECINAS_HUECO..n - VECINAS_HUECO];
    let factor = umbral / ancho as f32;
    cuenta.utiles += sumas.iter().filter(|&&suma| suma > 0.0).count() as u32;
    cuenta.huecos += sumas.iter().zip(centro).filter(|&(&suma, &p)| p < suma * factor).count() as u32;
    cuenta
}

/// Las `cuantas` posiciones del tanteo con más huecos, o la razón del tanteo
/// si ninguna destaca (o `None` si no hay señal).
fn mejores(tanteo: &[Cuenta], cuantas: usize) -> Result<Vec<usize>, Option<f64>> {
    let mut orden: Vec<usize> = (0..tanteo.len()).collect();
    orden.sort_by(|&a, &b| tanteo[b].fraccion().total_cmp(&tanteo[a].fraccion()));
    let (primeras, resto) = orden.split_at(cuantas.min(orden.len()));
    let razon_tanteo = razon(&tanteo[primeras[0]..=primeras[0]], &resto.iter().map(|&i| tanteo[i]).collect::<Vec<_>>());
    match razon_tanteo {
        Some(r) if r >= RAZON_TANTEO_MIN => Ok(primeras.to_vec()),
        otra => Err(otra),
    }
}

/// `cuantos` índices repartidos por igual entre 0 y `total`.
fn repartidos(total: usize, cuantos: usize) -> Vec<usize> {
    (0..cuantos.min(total)).map(|i| i * total / cuantos.min(total)).collect()
}

/// Razón entre la mejor candidata y la mediana de las referencias.
fn razon(candidatas: &[Cuenta], referencias: &[Cuenta]) -> Option<f64> {
    let mut total = Cuenta::default();
    candidatas.iter().chain(referencias).for_each(|c| total.sumar(*c));
    if total.lineas == 0 || (total.utiles as f64) < FRACCION_UTIL_MIN * total.lineas as f64 {
        return None;
    }
    let mejor = candidatas.iter().map(Cuenta::fraccion).fold(0.0, f64::max);
    let mut otras: Vec<f64> = referencias.iter().map(Cuenta::fraccion).collect();
    otras.sort_by(f64::total_cmp);
    let mediana = *otras.get(otras.len() / 2)?;
    Some(mejor / mediana)
}

// ---------------------------------------------------------------------------
// Las rejillas
// ---------------------------------------------------------------------------

/// Bancos, ventanas y memoria de trabajo: se crean una vez por análisis.
pub struct Rejillas {
    mp3: BancoMp3,
    mdct: Mdct,
    kbd: Vec<f32>,
    vorbis: Vec<f32>,
}

impl Default for Rejillas {
    fn default() -> Self {
        Self::nuevas()
    }
}

impl Rejillas {
    pub fn nuevas() -> Self {
        Rejillas {
            mp3: BancoMp3::nuevo(),
            mdct: Mdct::nueva(MUESTRAS_MDCT),
            kbd: ventana_kbd(MUESTRAS_MDCT, ALFA_KBD),
            vorbis: ventana_vorbis(MUESTRAS_MDCT),
        }
    }

    /// Mide las rejillas en un trozo de muestras seguidas (mono).
    pub fn medir(&mut self, x: &[f32]) -> Lectura {
        let (aac, vorbis) = self.medir_mdct(x);
        Lectura { mp3: self.medir_mp3(x), aac, vorbis }
    }

    fn medir_mp3(&mut self, x: &[f32]) -> Option<f64> {
        let granulos = granulos_mp3(x.len()).min(GRANULOS_FINOS);
        if granulos < GRANULOS_MIN {
            return None;
        }
        let banco = &mut self.mp3;
        // Tanteo, con unos gránulos repartidos: las 32 fases del banco × las 18
        // del gránulo.
        let sueltos = repartidos(granulos, GRANULOS_TANTEO);
        let mut tanteo = Vec::with_capacity(GRANULO);
        for fase in 0..SUBBANDAS {
            banco.analizar(x, fase, &sueltos);
            tanteo.extend((0..LINEAS_SUBBANDA).map(|q| banco.contar(q, &sueltos)));
        }
        let elegidas = match mejores(&tanteo, CANDIDATAS) {
            Ok(e) => e,
            Err(razon_tanteo) => return razon_tanteo,
        };
        let todos: Vec<usize> = (0..granulos).collect();
        let mut candidatas = Vec::new();
        for &p in &elegidas {
            banco.analizar(x, p / LINEAS_SUBBANDA, &todos);
            candidatas.push(banco.contar(p % LINEAS_SUBBANDA, &todos));
        }
        let fase_mejor = elegidas[0] / LINEAS_SUBBANDA;
        let mut referencias = Vec::new();
        for salto in SALTOS_FASE_REFERENCIA {
            banco.analizar(x, (fase_mejor + salto) % SUBBANDAS, &todos);
            referencias.extend((0..LINEAS_SUBBANDA).map(|q| banco.contar(q, &todos)));
        }
        razon(&candidatas, &referencias)
    }

    /// Razón con la ventana de AAC y con la de Vorbis.
    fn medir_mdct(&mut self, x: &[f32]) -> (Option<f64>, Option<f64>) {
        let tramas = tramas_mdct(x.len()).min(TRAMAS_FINAS);
        if tramas < TRAMAS_MIN {
            return (None, None);
        }
        let Rejillas { mdct, kbd, vorbis, .. } = self;
        let sueltas = repartidos(tramas, TRAMAS_TANTEO);
        let todas: Vec<usize> = (0..tramas).collect();
        let tanteo: Vec<Cuenta> = (0..LINEAS_MDCT).map(|o| mdct.contar(x, kbd, o, &sueltas)).collect();
        let candidatas = match mejores(&tanteo, CANDIDATAS) {
            Ok(c) => c,
            Err(razon_tanteo) => return (razon_tanteo, razon_tanteo),
        };
        let referencias: Vec<usize> = (0..REFERENCIAS).map(|r| (2 * r + 1) * LINEAS_MDCT / (2 * REFERENCIAS)).collect();
        let mut leer = |ventana: &[f32]| {
            let mut medir = |posiciones: &[usize]| posiciones.iter().map(|&o| mdct.contar(x, ventana, o, &todas)).collect::<Vec<_>>();
            let c = medir(&candidatas);
            razon(&c, &medir(&referencias))
        };
        (leer(kbd), leer(vorbis))
    }
}

/// Vectores de subbanda que hacen falta para `granulos` gránulos en cualquier fase.
fn pasos_mp3(granulos: usize) -> usize {
    LINEAS_SUBBANDA * granulos + MDCT_SUBBANDA
}

/// Gránulos que caben en `muestras`, en cualquier fase del banco.
fn granulos_mp3(muestras: usize) -> usize {
    let pasos = muestras.saturating_sub(TAPS_POLIFASE + SUBBANDAS) / SUBBANDAS;
    pasos.saturating_sub(MDCT_SUBBANDA) / LINEAS_SUBBANDA
}

/// Tramas de MDCT que caben en `muestras`, en cualquier posición.
fn tramas_mdct(muestras: usize) -> usize {
    match muestras.checked_sub(LINEAS_MDCT + MUESTRAS_MDCT) {
        Some(resto) => resto / LINEAS_MDCT + 1,
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// MP3: banco híbrido del codificador
// ---------------------------------------------------------------------------

struct BancoMp3 {
    /// Ventana de análisis al revés (la muestra más vieja primero).
    ventana: Vec<f32>,
    /// Cosenos del banco por columnas: [i][subbanda].
    matriz: Vec<[f32; SUBBANDAS]>,
    /// Ventana de la MDCT de 36 y DCT-IV de 18 a la que se reduce tras el
    /// pliegue: [línea][muestra plegada].
    ventana_mdct: [f32; MDCT_SUBBANDA],
    dct4: Vec<f32>,
    /// Signo de las muestras impares de cada subbanda (inversión de frecuencia).
    signo_impar: [f32; SUBBANDAS],
    /// (cs, ca) de cada mariposa.
    alias: Vec<(f32, f32)>,
    /// Vectores de subbanda por paso, y cuáles están ya calculados.
    subbandas: Vec<[f32; SUBBANDAS]>,
    calculado: Vec<bool>,
    z: Vec<f32>,
    lineas: Vec<f32>,
    sumas: Vec<f32>,
}

impl BancoMp3 {
    fn nuevo() -> Self {
        let mut d = vec![0.0f64; TAPS_POLIFASE];
        for (i, &v) in VENTANA_MPEG.iter().enumerate() {
            let v = v as f64 / ESCALA_VENTANA_MPEG;
            d[i] = v;
            if i != 0 {
                d[TAPS_POLIFASE - i] = if i % BLOQUE_POLIFASE == 0 { v } else { -v };
            }
        }
        let ventana = (0..TAPS_POLIFASE).map(|j| (d[TAPS_POLIFASE - 1 - j] / DIVISOR_ANALISIS) as f32).collect();
        let matriz = (0..BLOQUE_POLIFASE)
            .map(|i| std::array::from_fn(|k| ((2 * k + 1) as f64 * (i as f64 - DESFASE_POLIFASE) * PI / BLOQUE_POLIFASE as f64).cos() as f32))
            .collect();
        let ventana_mdct = std::array::from_fn(|i| (PI / MDCT_SUBBANDA as f64 * (i as f64 + 0.5)).sin() as f32);
        let dct4 = (0..LINEAS_SUBBANDA)
            .flat_map(|j| (0..LINEAS_SUBBANDA).map(move |m| (PI / LINEAS_SUBBANDA as f64 * (m as f64 + 0.5) * (j as f64 + 0.5)).cos() as f32))
            .collect();
        let alias = COEF_ALIAS.iter().map(|&c| ((1.0 / (1.0 + c * c).sqrt()) as f32, (c / (1.0 + c * c).sqrt()) as f32)).collect();
        BancoMp3 {
            ventana,
            matriz,
            ventana_mdct,
            dct4,
            signo_impar: std::array::from_fn(|k| if k % 2 == 1 { -1.0 } else { 1.0 }),
            alias,
            subbandas: Vec::new(),
            calculado: Vec::new(),
            z: vec![0.0; TAPS_POLIFASE],
            lineas: vec![0.0; GRANULO],
            sumas: Vec::new(),
        }
    }

    /// Subbandas de `x` en la fase `fase` (0..32), solo las que piden los
    /// `granulos` en cualquiera de sus 18 desfases.
    fn analizar(&mut self, x: &[f32], fase: usize, granulos: &[usize]) {
        let pasos = granulos.last().map_or(0, |&g| LINEAS_SUBBANDA * g + MDCT_SUBBANDA + LINEAS_SUBBANDA);
        self.subbandas.clear();
        self.subbandas.resize(pasos, [0.0; SUBBANDAS]);
        self.calculado.clear();
        self.calculado.resize(pasos, false);
        for &g in granulos {
            for m in LINEAS_SUBBANDA * g..(LINEAS_SUBBANDA * g + MDCT_SUBBANDA + LINEAS_SUBBANDA).min(pasos) {
                if !self.calculado[m] {
                    self.subbandas[m] = self.vector(x, fase + SUBBANDAS * m);
                    self.calculado[m] = true;
                }
            }
        }
    }

    /// Un vector de 32 subbandas con las 512 muestras que empiezan en `inicio`.
    fn vector(&mut self, x: &[f32], inicio: usize) -> [f32; SUBBANDAS] {
        let mut s = [0.0f32; SUBBANDAS];
        let Some(trozo) = x.get(inicio..inicio + TAPS_POLIFASE) else { return s };
        for ((z, &v), &w) in self.z.iter_mut().zip(trozo).zip(&self.ventana) {
            *z = v * w;
        }
        // Y[i] = Σ_j Z[i + 64 j], con Z contado desde la muestra más nueva;
        // S = M · Y, sumado por columnas.
        for (i, columna) in self.matriz.iter().enumerate() {
            let y: f32 = (0..BLOQUES_POLIFASE).map(|j| self.z[TAPS_POLIFASE - 1 - i - BLOQUE_POLIFASE * j]).sum();
            for (sk, &c) in s.iter_mut().zip(columna) {
                *sk += c * y;
            }
        }
        s
    }

    /// Huecos de los `granulos` con el desfase `q` (muestras de subbanda).
    fn contar(&mut self, q: usize, granulos: &[usize]) -> Cuenta {
        let mut total = Cuenta::default();
        let mut z = [[0.0f32; SUBBANDAS]; MDCT_SUBBANDA];
        let mut v = [[0.0f32; SUBBANDAS]; LINEAS_SUBBANDA];
        let mut x = [[0.0f32; SUBBANDAS]; LINEAS_SUBBANDA];
        let (h, t) = (LINEAS_SUBBANDA / 2, 3 * LINEAS_SUBBANDA / 2);
        for &g in granulos {
            let a = q + LINEAS_SUBBANDA * g;
            let Some(muestras) = self.subbandas.get(a..a + MDCT_SUBBANDA) else { break };
            // Ventana e inversión de frecuencia (subbandas impares, muestras impares).
            for (i, (zi, s)) in z.iter_mut().zip(muestras).enumerate() {
                let w = self.ventana_mdct[i];
                if i % 2 == 1 {
                    for ((d, &m), &signo) in zi.iter_mut().zip(s).zip(&self.signo_impar) {
                        *d = m * signo * w;
                    }
                } else {
                    for (d, &m) in zi.iter_mut().zip(s) {
                        *d = m * w;
                    }
                }
            }
            // Pliegue TDAC (−c_r − d, a − b_r) y DCT-IV de 18, por subbandas a la vez.
            for i in 0..h {
                for k in 0..SUBBANDAS {
                    v[i][k] = -z[t - 1 - i][k] - z[t + i][k];
                    v[h + i][k] = z[i][k] - z[LINEAS_SUBBANDA - 1 - i][k];
                }
            }
            for (j, xj) in x.iter_mut().enumerate() {
                *xj = [0.0; SUBBANDAS];
                for (&c, vm) in self.dct4[j * LINEAS_SUBBANDA..(j + 1) * LINEAS_SUBBANDA].iter().zip(&v) {
                    for (d, &m) in xj.iter_mut().zip(vm) {
                        *d += c * m;
                    }
                }
            }
            // Mariposas antialias entre cada subbanda y la de debajo.
            for k in 1..SUBBANDAS {
                for (i, &(cs, ca)) in self.alias.iter().enumerate() {
                    let (bu, bd) = (x[LINEAS_SUBBANDA - 1 - i][k - 1], x[i][k]);
                    x[LINEAS_SUBBANDA - 1 - i][k - 1] = bu * cs + bd * ca;
                    x[i][k] = bd * cs - bu * ca;
                }
            }
            // Las líneas en orden de frecuencia: subbanda × 18 + línea.
            for k in 0..SUBBANDAS {
                for (j, xj) in x.iter().enumerate() {
                    self.lineas[k * LINEAS_SUBBANDA + j] = xj[k] * xj[k];
                }
            }
            total.sumar(contar_huecos(&self.lineas, &mut self.sumas));
        }
        total
    }
}

// ---------------------------------------------------------------------------
// AAC y Vorbis: MDCT rápida
// ---------------------------------------------------------------------------

/// MDCT de `n` muestras (n/2 líneas): pliegue TDAC + DCT-IV por una FFT
/// compleja de n/4.
struct Mdct {
    n: usize,
    fft: Arc<dyn Fft<f32>>,
    giro_antes: Vec<Complex<f32>>,
    giro_despues: Vec<Complex<f32>>,
    con_ventana: Vec<f32>,
    plegado: Vec<f32>,
    trabajo: Vec<Complex<f32>>,
    temporal: Vec<Complex<f32>>,
    coeficientes: Vec<f32>,
    potencias: Vec<f32>,
    sumas: Vec<f32>,
}

impl Mdct {
    fn nueva(n: usize) -> Self {
        let m = n / 2;
        let fft = FftPlanner::new().plan_fft_forward(m / 2);
        let giro = |angulo: f64| Complex::new(angulo.cos() as f32, angulo.sin() as f32);
        let giro_antes = (0..m / 2).map(|i| giro(-PI * (4 * i + 1) as f64 / (4 * m) as f64)).collect();
        let giro_despues = (0..m / 2).map(|k| giro(-PI * k as f64 / m as f64)).collect();
        let temporal = vec![Complex::default(); fft.get_inplace_scratch_len()];
        Mdct {
            n,
            fft,
            giro_antes,
            giro_despues,
            con_ventana: vec![0.0; n],
            plegado: vec![0.0; m],
            trabajo: vec![Complex::default(); m / 2],
            temporal,
            coeficientes: vec![0.0; m],
            potencias: vec![0.0; m],
            sumas: Vec::new(),
        }
    }

    /// Las n/2 líneas de `x` (n muestras ya con su ventana).
    fn transformar(&mut self, x: &[f32]) {
        let m = self.n / 2;
        let (h, t) = (m / 2, 3 * m / 2);
        // Pliegue: (−c_r − d, a − b_r) con x = (a, b, c, d).
        for i in 0..h {
            self.plegado[i] = -x[t - 1 - i] - x[t + i];
            self.plegado[h + i] = x[i] - x[m - 1 - i];
        }
        self.transformar_plegado();
    }

    /// DCT-IV de lo plegado, por una FFT de m/2.
    fn transformar_plegado(&mut self) {
        let m = self.n / 2;
        for (i, (c, &g)) in self.trabajo.iter_mut().zip(&self.giro_antes).enumerate() {
            *c = Complex::new(self.plegado[2 * i], self.plegado[m - 1 - 2 * i]) * g;
        }
        self.fft.process_with_scratch(&mut self.trabajo, &mut self.temporal);
        for (k, (c, &g)) in self.trabajo.iter().zip(&self.giro_despues).enumerate() {
            let y = c * g;
            self.coeficientes[2 * k] = y.re;
            self.coeficientes[m - 1 - 2 * k] = -y.im;
        }
    }

    /// Huecos de las `tramas` (índices) de la rejilla que empieza en `desde`.
    fn contar(&mut self, x: &[f32], ventana: &[f32], desde: usize, tramas: &[usize]) -> Cuenta {
        let mut total = Cuenta::default();
        for &t in tramas {
            let inicio = desde + t * self.n / 2;
            let Some(trozo) = x.get(inicio..inicio + self.n) else { break };
            let mut entrada = std::mem::take(&mut self.con_ventana);
            for ((e, &v), &w) in entrada.iter_mut().zip(trozo).zip(ventana) {
                *e = v * w;
            }
            self.transformar(&entrada);
            self.con_ventana = entrada;
            for (p, &c) in self.potencias.iter_mut().zip(&self.coeficientes) {
                *p = c * c;
            }
            total.sumar(contar_huecos(&self.potencias, &mut self.sumas));
        }
        total
    }
}

/// Función de Bessel modificada I₀, por su serie.
fn bessel_i0(x: f64) -> f64 {
    let cuarto = x * x / 4.0;
    let (mut suma, mut termino) = (1.0, 1.0);
    for k in 1..TERMINOS_BESSEL {
        termino *= cuarto / (k * k) as f64;
        suma += termino;
        if termino < suma * PRECISION_BESSEL {
            break;
        }
    }
    suma
}

/// Ventana KBD (Kaiser-Bessel derivada) de `n` muestras, la de AAC.
fn ventana_kbd(n: usize, alfa: f64) -> Vec<f32> {
    let m = n / 2;
    let kaiser: Vec<f64> = (0..=m)
        .map(|j| {
            let r = 2.0 * j as f64 / m as f64 - 1.0;
            bessel_i0(PI * alfa * (1.0 - r * r).max(0.0).sqrt())
        })
        .collect();
    let total: f64 = kaiser.iter().sum();
    let mut acumulado = 0.0;
    let mitad: Vec<f32> = kaiser[..m]
        .iter()
        .map(|&k| {
            acumulado += k;
            (acumulado / total).sqrt() as f32
        })
        .collect();
    mitad.iter().chain(mitad.iter().rev()).copied().collect()
}

/// Ventana de Vorbis: sin(π/2 · sin²(π (i + ½) / n)).
fn ventana_vorbis(n: usize) -> Vec<f32> {
    (0..n).map(|i| (PI / 2.0 * (PI * (i as f64 + 0.5) / n as f64).sin().powi(2)).sin() as f32).collect()
}

/// Un «códec» AAC para las pruebas: MDCT con ventana KBD cada 1024 muestras,
/// sin las líneas desde `lineas_max` y con las flojas a cero (como al
/// cuantizar), y vuelta atrás con solapamiento. Sale redondeado a 16 bits.
#[cfg(test)]
pub(super) fn por_un_codec_aac(x: &[f32], lineas_max: usize) -> Vec<f32> {
    const PASOS_16: f32 = 32_768.0;
    /// Como un códec a poca tasa: el tercio más flojo de las líneas, a cero.
    const PARTES_A_CERO: usize = 3;
    let mut mdct = Mdct::nueva(MUESTRAS_MDCT);
    let ventana = ventana_kbd(MUESTRAS_MDCT, ALFA_KBD);
    let (m, h, t) = (LINEAS_MDCT, LINEAS_MDCT / 2, 3 * LINEAS_MDCT / 2);
    let mut y = vec![0.0f32; x.len()];
    let mut inicio = 0;
    while inicio + MUESTRAS_MDCT <= x.len() {
        let trozo: Vec<f32> = x[inicio..inicio + MUESTRAS_MDCT].iter().zip(&ventana).map(|(v, w)| v * w).collect();
        mdct.transformar(&trozo);
        let mut lineas = mdct.coeficientes.clone();
        let mut orden: Vec<f32> = lineas[..lineas_max].iter().map(|v| v.abs()).collect();
        orden.sort_by(f32::total_cmp);
        let umbral = orden[orden.len() / PARTES_A_CERO];
        for (k, v) in lineas.iter_mut().enumerate() {
            if k >= lineas_max || v.abs() < umbral {
                *v = 0.0;
            }
        }
        // Inversa: la DCT-IV es su propia inversa (×2/m) y el pliegue se deshace.
        mdct.plegado.copy_from_slice(&lineas);
        mdct.transformar_plegado();
        let v: Vec<f32> = mdct.coeficientes.iter().map(|c| c * 2.0 / m as f32).collect();
        let mut salida = vec![0.0f32; MUESTRAS_MDCT];
        for i in 0..h {
            salida[t - 1 - i] = -v[i];
            salida[t + i] = -v[i];
            salida[i] = v[h + i];
            salida[m - 1 - i] = -v[h + i];
        }
        for ((d, s), w) in y[inicio..inicio + MUESTRAS_MDCT].iter_mut().zip(&salida).zip(&ventana) {
            *d += s * w;
        }
        inicio += LINEAS_MDCT;
    }
    y.iter().map(|v| (v * PASOS_16).round() / PASOS_16).collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const FRECUENCIA: f64 = 44_100.0;
    const MUESTRAS_SENO: usize = 8192;
    const MUESTRAS_RUIDO: usize = 48_000;
    const GRANULOS_SENO: [usize; 3] = [0, 4, 8];
    /// Error relativo de la MDCT rápida, en potencia.
    const ERROR_MDCT_MAX: f64 = 1e-8;
    /// Fuga máxima a las subbandas no vecinas, en potencia (−80 dB).
    const FUGA_MAX: f64 = 1e-8;
    /// Ruido «musical»: un polo que inclina el espectro, y su nivel.
    const POLO_RUIDO: f32 = 0.9;
    const NIVEL_RUIDO: f32 = 0.1;
    /// El original queda en lo de un genuino; tras el códec, muy por encima.
    const RAZON_ORIGINAL_MAX: f64 = 1.6;
    const RAZON_CODEC_MIN: f64 = 4.0;

    fn azar(semilla: u64) -> impl FnMut() -> f32 {
        let mut estado = semilla;
        move || {
            estado ^= estado << 13;
            estado ^= estado >> 7;
            estado ^= estado << 17;
            ((estado >> 11) as f64 / (1u64 << 53) as f64 - 0.5) as f32
        }
    }

    /// MDCT directa, para comprobar la rápida.
    fn mdct_directa(x: &[f32]) -> Vec<f64> {
        let n = x.len();
        (0..n / 2)
            .map(|k| (0..n).map(|i| x[i] as f64 * (2.0 * PI / n as f64 * (i as f64 + 0.5 + n as f64 / 4.0) * (k as f64 + 0.5)).cos()).sum())
            .collect()
    }

    #[test]
    fn la_mdct_rapida_da_lo_mismo_que_la_directa() {
        let mut a = azar(7);
        let x: Vec<f32> = (0..MUESTRAS_MDCT).map(|_| a()).collect();
        let mut mdct = Mdct::nueva(MUESTRAS_MDCT);
        mdct.transformar(&x);
        let directa = mdct_directa(&x);
        let mayor = directa.iter().fold(0.0f64, |m, v| m.max(v * v));
        for (c, d) in mdct.coeficientes.iter().zip(&directa) {
            assert!((*c as f64 - d).powi(2) <= ERROR_MDCT_MAX * mayor, "{c} vs {d}");
        }
    }

    #[test]
    fn el_banco_mp3_separa_las_subbandas() {
        let subbanda = 5;
        let hz = (subbanda as f64 + 0.5) * FRECUENCIA / (2 * SUBBANDAS) as f64;
        let x: Vec<f32> = (0..MUESTRAS_SENO).map(|i| (2.0 * PI * hz * i as f64 / FRECUENCIA).sin() as f32).collect();
        let mut banco = BancoMp3::nuevo();
        banco.analizar(&x, 0, &GRANULOS_SENO);
        let calculadas = || banco.subbandas.iter().zip(&banco.calculado).filter(|(_, &c)| c).map(|(s, _)| s);
        let energia: Vec<f64> = (0..SUBBANDAS).map(|k| calculadas().map(|s| (s[k] as f64).powi(2)).sum()).collect();
        let propia = energia[subbanda];
        for (k, &e) in energia.iter().enumerate() {
            if k.abs_diff(subbanda) > 1 {
                assert!(e < propia * FUGA_MAX, "subbanda {k}: {} dB", DB_POTENCIA * (e / propia).log10());
            }
        }
    }

    /// Ruido con la inclinación de la música.
    fn ruido_musical(largo: usize) -> Vec<f32> {
        let mut a = azar(3);
        let mut previo = 0.0;
        (0..largo)
            .map(|_| {
                previo = POLO_RUIDO * previo + a();
                previo * NIVEL_RUIDO
            })
            .collect()
    }

    fn senal(codec: bool) -> Vec<f32> {
        let x = ruido_musical(MUESTRAS_RUIDO);
        if codec { por_un_codec_aac(&x, LINEAS_MDCT) } else { x }
    }

    #[test]
    fn la_rejilla_de_aac_aparece_tras_el_codec_y_no_en_el_original() {
        let mut r = Rejillas::nuevas();
        let original = r.medir(&senal(false));
        let codificada = r.medir(&senal(true));
        for codec in Codec::TODOS {
            let v = original.razon(codec).unwrap();
            assert!(v < RAZON_ORIGINAL_MAX, "{codec:?} en el original: {v}");
        }
        let aac = codificada.aac.unwrap();
        assert!(aac > RAZON_CODEC_MIN, "AAC tras el códec: {aac}");
        assert!(codificada.mp3.unwrap() < 1.6, "{codificada:?}");
    }
}

