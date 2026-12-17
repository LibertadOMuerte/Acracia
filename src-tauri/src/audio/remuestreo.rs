//! Remuestreo de alta calidad para la **frecuencia de salida fija** (§4d).
//!
//! Se usa cuando el DAC no puede cambiar de frecuencia (o el usuario prefiere
//! no cambiarla): las pistas de otra frecuencia se convierten aquí, en 64
//! bits, antes del dither. Las pistas que ya están a la frecuencia fijada no
//! pasan por este módulo y siguen saliendo bit-perfect.
//!
//! Conversión racional exacta `L/M` con un filtro FIR polifásico:
//!
//! - Prototipo: sinc enventanado con Kaiser, diseñado en 64 bits para cada
//!   par de frecuencias, con **180 dB** de rechazo (`RECHAZO_DB`): por debajo
//!   del ruido de cualquier DAC y de la cuantización de 24 bits (−144 dB).
//! - Banda de paso plana hasta el 95 % de la frecuencia de Nyquist más baja
//!   de las dos (20,95 kHz cuando una de ellas es 44.1 kHz; a 88.2 kHz o más,
//!   hasta 24 kHz como mínimo) y rechazo completo **desde** esa frecuencia de
//!   Nyquist: no queda aliasing ni imágenes por encima del rechazo de diseño.
//! - La relación es exacta (p. ej. 96 → 44.1 kHz es 147/320): no hay deriva
//!   ni interpolación entre fases.
//! - **Fase** (`Fase`): *lineal* (simétrico: la mitad de la oscilación del
//!   filtro, el *ringing*, llega **antes** de cada golpe: pre-eco), *mínima*
//!   (toda la oscilación queda después del golpe, donde el oído la enmascara)
//!   o *intermedia* (mitad y mitad). La magnitud es la misma en los tres: solo
//!   cambia cuándo suena el ringing. La versión de fase mínima se obtiene del
//!   prototipo lineal por el cepstro real (transformada de Hilbert del
//!   logaritmo de la magnitud), y la intermedia mezcla las dos fases.
//!
//! El retardo del filtro se compensa: la salida empieza alineada con la
//! entrada y `terminar` entrega la cola, de modo que `n` frames de entrada
//! dan exactamente `ceil(n·L/M)` de salida. Entre pistas de un mismo álbum el
//! estado se conserva (gapless sin costura).

use super::cache_disenos::CacheDisenos;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};

use super::DB_POTENCIA;
use crate::tiempo::MS_POR_SEGUNDO;

/// Rechazo de la banda eliminada, en dB. Queda muy por debajo del ruido de
/// cuantización de 24 bits (−144 dB).
pub const RECHAZO_DB: f64 = 180.0;
// Fórmulas de Kaiser para un FIR con ventana: longitud y β según el rechazo
// (los usan también la conversión de DSD y el modulador).
pub(crate) const KAISER_BASE_LONGITUD_DB: f64 = 7.95;
pub(crate) const KAISER_PENDIENTE_LONGITUD: f64 = 2.285;
const KAISER_FACTOR_BETA: f64 = 0.1102;
const KAISER_BASE_BETA_DB: f64 = 8.7;

/// Atenuación con la que se diseña el Kaiser: la fórmula de su longitud es
/// aproximada y se queda unos dB corta en las transiciones estrechas.
const DISENO_DB: f64 = RECHAZO_DB + 12.0;
/// La serie de la función de Bessel se corta cuando un término es menor que
/// esta fracción de la suma.
const TOLERANCIA_BESSEL: f64 = 1e-18;

/// Banda de paso: plana hasta el 95 % de Nyquist o, a frecuencias altas,
/// hasta 24 kHz (o el 80 %), que es todo lo audible.
const PASO_FRACCION_NYQUIST: f64 = 0.95;
const PASO_FRACCION_MIN: f64 = 0.8;
const PASO_PLANO_HZ: f64 = 24_000.0;
/// Acumuladores del producto escalar; los coeficientes por fase son múltiplo.
const ACUMULADORES: usize = 4;
/// Coeficientes de más por fase en mínima e intermedia, y largo de la
/// intermedia frente a la lineal (unos 7/4).
const TOMAS_EXTRA_FASE: usize = 4;
const LARGO_INTERMEDIA: (usize, usize) = (7, 4);
/// Un arco de la ventana circular sirve si su máximo no pasa de este factor
/// del mejor.
const UMBRAL_ARCO: f64 = 4.0;
/// Puntos de la rejilla del cepstro por coeficiente del prototipo: la
/// transición es tan abrupta (de 0 a −184 dB en 1 kHz) que el cepstro decae
/// despacio, y con menos puntos se solapa y deja un eco de −100 dB a media
/// rejilla.
const REJILLA_CEPSTRO: usize = 128;
/// La banda eliminada se allana a estos dB por debajo del rechazo.
const ALLANADO_DB: f64 = 4.0;
/// Frecuencia (graves) a la que se mide el retardo de grupo.
const RETARDO_HZ: f64 = 1000.0;
/// Margen a cada lado del tramo que se interpola, en muestras de diseño.
const MARGEN_INTERPOLACION: usize = 8;
/// El pre-eco no cuenta estas muestras justo antes del pico (la subida del
/// impulso), ni la energía de menos de este mínimo.
const SUBIDA_MUESTRAS: usize = 4;
const ENERGIA_MIN: f64 = 1e-30;
/// Frames de silencio que se añaden en cada vuelta al sacar la cola.
const RELLENO_COLA: usize = 256;
/// Diseños de remuestreo que se guardan (entrada, salida y fase).
const MAX_DISENOS: usize = 8;

/// Frecuencias que se pueden fijar.
pub const FRECUENCIAS: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Dónde queda la oscilación (ringing) del filtro respecto a cada golpe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Fase {
    /// Simétrica: sin distorsión de fase, con pre-eco.
    Lineal,
    /// La mitad del pre-eco de la lineal.
    Intermedia,
    /// Sin pre-eco: todo el ringing después del golpe.
    #[default]
    Minima,
}

impl Fase {
    pub fn nombre(&self) -> &'static str {
        match self {
            Fase::Lineal => "fase lineal",
            Fase::Intermedia => "fase intermedia",
            Fase::Minima => "fase mínima",
        }
    }

    /// Peso de la fase mínima en la mezcla (0 = lineal, 1 = mínima).
    fn alfa(&self) -> f64 {
        match self {
            Fase::Lineal => 0.0,
            Fase::Intermedia => 0.5,
            Fase::Minima => 1.0,
        }
    }
}

/// Lo que hace el remuestreador (para la ruta de señal).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct InfoRemuestreo {
    pub entrada: u32,
    pub salida: u32,
    /// Coeficientes que intervienen en cada muestra de salida.
    pub coeficientes: usize,
    pub rechazo_db: f64,
    /// Fin de la banda de paso plana, en Hz.
    pub banda_hz: f64,
    pub fase: Fase,
    /// Retardo del filtro (compensado), en milisegundos.
    pub retardo_ms: f64,
    /// Energía del ringing que llega antes de cada golpe frente a la total
    /// del filtro, en dB: el pre-eco (nada en fase mínima).
    pub preeco_db: f64,
}

fn mcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        mcd(b, a % b)
    }
}

/// Función de Bessel modificada de primera especie y orden 0.
fn bessel_i0(x: f64) -> f64 {
    let (mut suma, mut termino, mut k) = (1.0, 1.0, 1.0);
    let cuarto = x * x / 4.0;
    while termino > suma * TOLERANCIA_BESSEL {
        termino *= cuarto / (k * k);
        suma += termino;
        k += 1.0;
    }
    suma
}

/// Parámetros del prototipo para una conversión.
struct Parametros {
    l: usize,
    m: usize,
    /// Coeficientes por fase (múltiplo de `ACUMULADORES`).
    tomas: usize,
    /// Fin de la banda de paso y frecuencia de Nyquist más baja, en Hz.
    paso: f64,
    corte: f64,
    beta: f64,
}

fn parametros(entrada: u32, salida: u32) -> Parametros {
    let g = mcd(entrada, salida).max(1);
    let (l, m) = ((salida / g) as usize, (entrada / g) as usize);
    // Transición del 95 % de Nyquist (de la menor) a Nyquist. A frecuencias
    // altas basta con dejar plano hasta 24 kHz (o el 80 %): todo lo audible
    // igual de plano, con filtros mucho más cortos.
    let corte = entrada.min(salida) as f64 / 2.0;
    let paso = (PASO_FRACCION_NYQUIST * corte).min((PASO_FRACCION_MIN * corte).max(PASO_PLANO_HZ));
    let transicion = (corte - paso) / entrada as f64; // en ciclos por muestra de entrada
    let tomas = ((DISENO_DB - KAISER_BASE_LONGITUD_DB) / (KAISER_PENDIENTE_LONGITUD * 2.0 * std::f64::consts::PI * transicion)).ceil() as usize;
    let tomas = tomas.div_ceil(ACUMULADORES) * ACUMULADORES;
    Parametros { l, m, tomas, paso, corte, beta: KAISER_FACTOR_BETA * (DISENO_DB - KAISER_BASE_BETA_DB) }
}

/// Sinc enventanado con Kaiser: `x` muestras desde el centro, `fc` en ciclos
/// por muestra, `mitad` = semiancho de la ventana en muestras.
fn sinc_kaiser(x: f64, fc: f64, mitad: f64, beta: f64, i0_beta: f64) -> f64 {
    let seno = if x == 0.0 { 2.0 * fc } else { (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x) };
    let r = x / mitad;
    seno * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0_beta
}

/// FIR de fase lineal para las dos direcciones de conversión DSD.
/// Cada etapa decide la longitud y el corte en ciclos por muestra.
pub(super) fn coeficientes_paso_bajo(n: usize, corte: f64, rechazo_db: f64, ganancia: f64) -> Vec<f64> {
    let beta = KAISER_FACTOR_BETA * (rechazo_db - KAISER_BASE_BETA_DB);
    let i0_beta = bessel_i0(beta);
    let centro = (n - 1) as f64 / 2.0;
    let mut h: Vec<_> = (0..n)
        .map(|i| sinc_kaiser(i as f64 - centro, corte, centro, beta, i0_beta))
        .collect();
    let suma: f64 = h.iter().sum();
    for c in &mut h {
        *c *= ganancia / suma;
    }
    h
}

/// Filtro listo para usar: coeficientes por fases y retardo.
struct Diseno {
    l: usize,
    m: usize,
    tomas: usize,
    /// `l` fases de `tomas` coeficientes, cada una en orden de entrada
    /// (el más antiguo primero).
    coef: Vec<f64>,
    /// Retardo compensado, en muestras de la frecuencia intermedia `L·fe`.
    retardo: usize,
    banda_hz: f64,
    preeco_db: f64,
}

/// Prototipo de fase lineal a la frecuencia intermedia `L·fe` (exacto, en el
/// dominio del tiempo). Devuelve los coeficientes y su retardo.
fn prototipo_lineal(p: &Parametros, entrada: u32) -> (Vec<f64>, usize) {
    let n = p.tomas * p.l;
    let i0_beta = bessel_i0(p.beta);
    // Frecuencia de corte (centro de la transición) relativa a la
    // frecuencia intermedia.
    let fc = (p.paso + p.corte) / 2.0 / (entrada as f64 * p.l as f64);
    // Centro en una muestra entera (longitud efectiva impar, n − 1): así el
    // retardo es un número entero de muestras intermedias y se compensa
    // exactamente.
    let centro = (n / 2) as f64;
    let h = (0..n)
        .map(|k| if k == 0 { 0.0 } else { sinc_kaiser(k as f64 - centro, fc, centro, p.beta, i0_beta) })
        .collect();
    (h, n / 2)
}

/// Comienzo de la ventana circular de `w` muestras que deja fuera lo menos
/// posible: la de menor amplitud máxima fuera de ella. (Por energía no
/// vale: unas colas a −100 dB no pesan nada en energía y sí en el rechazo.)
/// Entre las casi iguales (fuera solo queda ruido numérico), la que empieza
/// más tarde: el hueco sobrante queda al final y no añade retardo.
fn ventana(h: &[f64], w: usize) -> usize {
    let n = h.len();
    if w >= n {
        return 0;
    }
    // Máximo de cada arco complementario de c = n − w muestras que empieza
    // en j, con una cola monótona sobre la señal duplicada.
    let c = n - w;
    let mut cola: std::collections::VecDeque<usize> = Default::default();
    let mut arcos = vec![0.0; n];
    for i in 0..n + c - 1 {
        let v = h[i % n].abs();
        while cola.back().is_some_and(|&j| h[j % n].abs() <= v) {
            cola.pop_back();
        }
        cola.push_back(i);
        if cola.front().is_some_and(|&j| j + c <= i) {
            cola.pop_front();
        }
        if i + 1 >= c {
            arcos[i + 1 - c] = h[cola[0] % n].abs();
        }
    }
    let (mut j, mejor) = arcos.iter().enumerate().fold((0, f64::INFINITY), |(k, m), (i, &a)| if a < m { (i, a) } else { (k, m) });
    let umbral = mejor * UMBRAL_ARCO;
    for _ in 0..n {
        let siguiente = (j + 1) % n;
        if arcos[siguiente] > umbral {
            break;
        }
        j = siguiente;
    }
    // El arco ocupa [j, j + c); la ventana empieza después.
    (j + c) % n
}

/// Índice circular `i` de un período `n` como desplazamiento con signo.
fn con_signo(i: usize, n: usize) -> f64 {
    if i > n / 2 {
        i as f64 - n as f64
    } else {
        i as f64
    }
}

/// Coeficientes por fase de la versión de fase mínima o intermedia. La
/// mínima dura lo mismo que la lineal (sus ceros son los mismos, reflejados
/// dentro del círculo unidad); la intermedia no es un FIR exacto y necesita
/// unos 7/4 de la longitud para que lo que se recorta quede bajo el rechazo.
fn tomas_con_fase(p: &Parametros, fase: Fase) -> usize {
    match fase {
        Fase::Lineal => p.tomas,
        Fase::Minima => p.tomas + TOMAS_EXTRA_FASE,
        Fase::Intermedia => {
            let (num, den) = LARGO_INTERMEDIA;
            (p.tomas * num / den).div_ceil(ACUMULADORES) * ACUMULADORES + TOMAS_EXTRA_FASE
        }
    }
}

/// Prototipo de fase mínima o intermedia a la frecuencia intermedia `L·fe`.
///
/// 1. El prototipo lineal se diseña a una frecuencia baja `fd` (la de
///    entrada, o el doble al subir de frecuencia): es de banda limitada, así
///    que ahí ya está descrito por completo y las FFT son pequeñas.
/// 2. Fase mínima por el cepstro real: `φ_min` es la transformada de Hilbert
///    de `ln|H|` (continua, sin saltos de 2π). La intermedia es
///    `α·φ_min + (1 − α)·φ_lineal`. La banda eliminada se allana a 4 dB por
///    debajo del rechazo (`|H|² + ε²`): sus ceros, con un `ln` que cae a −∞,
///    darían un cepstro sin fin que se solapa y deja ecos.
/// 3. Se pasa a `L·fe` por interpolación de banda limitada (relleno de ceros
///    en el espectro): exacta para un filtro sin nada por encima de `fd/2`.
fn prototipo_con_fase(p: &Parametros, entrada: u32, salida: u32, fase: Fase) -> (Vec<f64>, usize) {
    let r = if salida < entrada { 1 } else { 2 };
    let fd = r as f64 * entrada as f64;
    // Longitud impar con centro entero.
    let nd = p.tomas * r - 1;
    let cd = (nd - 1) / 2;
    let fc = (p.paso + p.corte) / 2.0 / fd;
    let i0_beta = bessel_i0(p.beta);
    let mut lineal: Vec<f64> = (0..nd).map(|k| sinc_kaiser(k as f64 - cd as f64, fc, cd as f64, p.beta, i0_beta)).collect();
    let suma: f64 = lineal.iter().sum();
    lineal.iter_mut().for_each(|c| *c /= suma);

    let mut plan = RealFftPlanner::<f64>::new();
    let n = (REJILLA_CEPSTRO * nd).next_power_of_two();
    let bins = n / 2 + 1;
    let directa = plan.plan_fft_forward(n);
    let inversa = plan.plan_fft_inverse(n);
    let mut x = lineal;
    x.resize(n, 0.0);
    let mut espectro = vec![Complex::new(0.0, 0.0); bins];
    directa.process(&mut x, &mut espectro).expect("FFT directa");
    let epsilon2 = 10f64.powf(-(RECHAZO_DB + ALLANADO_DB) / DB_POTENCIA);
    let mut log: Vec<Complex<f64>> = espectro.iter().map(|z| Complex::new(0.5 * (z.norm_sqr() + epsilon2).ln(), 0.0)).collect();
    let mut cepstro = vec![0.0; n];
    inversa.process(&mut log, &mut cepstro).expect("FFT inversa");
    // Plegado a la parte causal: c[0], 2c[n], c[n/2], 0.
    let escala = 1.0 / n as f64;
    for (i, c) in cepstro.iter_mut().enumerate() {
        *c *= escala
            * match i {
                0 => 1.0,
                i if i < n / 2 => 2.0,
                i if i == n / 2 => 1.0,
                _ => 0.0,
            };
    }
    let mut minimo = vec![Complex::new(0.0, 0.0); bins];
    directa.process(&mut cepstro, &mut minimo).expect("FFT directa");
    // Mezcla de fases y vuelta al tiempo.
    let alfa = fase.alfa();
    let fases: Vec<f64> = (0..bins)
        .map(|k| {
            let w = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
            alfa * minimo[k].im - (1.0 - alfa) * w * cd as f64
        })
        .collect();
    for k in 0..bins {
        espectro[k] = Complex::from_polar(minimo[k].re.exp(), fases[k]);
    }
    espectro[0].im = 0.0;
    espectro[bins - 1].im = 0.0;
    let mut h = vec![0.0; n];
    inversa.process(&mut espectro, &mut h).expect("FFT inversa");
    h.iter_mut().for_each(|v| *v *= escala);
    // Retardo de grupo en graves (a ~1 kHz), en muestras de `fd` desde h[0].
    let k1 = ((RETARDO_HZ / fd * n as f64).round() as usize).max(1);
    let retardo_d = -fases[k1] / (2.0 * std::f64::consts::PI * k1 as f64 / n as f64);

    // Tramo que se interpola: la ventana útil y un margen a cada lado (la
    // subida del impulso empieza algo antes de su primera muestra).
    let tomas = tomas_con_fase(p, fase);
    let margen = MARGEN_INTERPOLACION * r;
    let util = tomas * r;
    let desde = (ventana(&h, util) + n - margen) % n;
    let corto: Vec<f64> = (0..util + 2 * margen).map(|i| h[(desde + i) % n]).collect();

    // Interpolación de banda limitada a `L·fe` (= fd·L/r).
    let n2 = (2 * corto.len()).next_power_of_two();
    let nl = n2 * p.l / r;
    let mut x = corto;
    x.resize(n2, 0.0);
    let mut corto_espectro = vec![Complex::new(0.0, 0.0); n2 / 2 + 1];
    plan.plan_fft_forward(n2).process(&mut x, &mut corto_espectro).expect("FFT directa");
    let mut largo_espectro = vec![Complex::new(0.0, 0.0); nl / 2 + 1];
    // Sin la componente de Nyquist de `fd` (está en la banda eliminada).
    largo_espectro[..n2 / 2].copy_from_slice(&corto_espectro[..n2 / 2]);
    let mut largo = vec![0.0; nl];
    plan.plan_fft_inverse(nl).process(&mut largo_espectro, &mut largo).expect("FFT inversa");
    let total = tomas * p.l;
    let inicio = ventana(&largo, total);
    let h: Vec<f64> = (0..total).map(|i| largo[(inicio + i) % nl]).collect();
    // Retardo desde la primera muestra del filtro final.
    let retardo = (retardo_d - con_signo(desde, n)) * p.l as f64 / r as f64 - con_signo(inicio, nl);
    (h, (retardo.round().max(0.0) as usize).min(total - 1))
}

/// Pre-eco: energía que llega antes del golpe, frente a la total, en dB.
/// No cuenta las cuatro muestras (de la frecuencia más baja de las dos;
/// `periodo` en muestras intermedias) justo antes del pico: eso es la propia
/// subida del impulso, no ringing.
fn preeco_db(h: &[f64], periodo: usize) -> f64 {
    let pico = h.iter().enumerate().fold((0, 0.0f64), |(i, a), (k, v)| if v.abs() > a { (k, v.abs()) } else { (i, a) }).0;
    let total: f64 = h.iter().map(|v| v * v).sum();
    let antes: f64 = h[..pico.saturating_sub(SUBIDA_MUESTRAS * periodo)].iter().map(|v| v * v).sum();
    DB_POTENCIA * (antes / total).max(ENERGIA_MIN).log10()
}

fn disenar(entrada: u32, salida: u32, fase: Fase) -> Diseno {
    let p = parametros(entrada, salida);
    let (mut h, retardo) = match fase {
        Fase::Lineal => prototipo_lineal(&p, entrada),
        _ => prototipo_con_fase(&p, entrada, salida, fase),
    };
    // Ganancia L (compensa los ceros de la interpolación), exacta en continua.
    let suma: f64 = h.iter().sum();
    let ganancia = p.l as f64 / suma;
    h.iter_mut().for_each(|c| *c *= ganancia);
    let preeco_db = preeco_db(&h, p.l.max(p.m));
    let tomas = tomas_con_fase(&p, fase);
    debug_assert_eq!(h.len(), tomas * p.l);
    // Fases: y[n] = Σ_j x[base − j] · h[fase + j·L]; se guardan al revés
    // para recorrer la entrada hacia delante.
    let mut coef = vec![0.0; h.len()];
    for f in 0..p.l {
        for j in 0..tomas {
            coef[f * tomas + (tomas - 1 - j)] = h[f + j * p.l];
        }
    }
    Diseno { l: p.l, m: p.m, tomas, coef, retardo, banda_hz: p.paso, preeco_db }
}

/// Diseños ya calculados: una búsqueda vuelve a crear el remuestreador y no
/// debe repetir el diseño (hasta ~0,2 s en fase mínima).
fn diseno(entrada: u32, salida: u32, fase: Fase) -> Arc<Diseno> {
    static CACHE: CacheDisenos<(u32, u32, Fase), Diseno> = CacheDisenos::nueva(MAX_DISENOS);
    CACHE.obtener((entrada, salida, fase), || disenar(entrada, salida, fase))
}

/// Calcula de antemano el filtro de una conversión (p. ej. para la pista
/// siguiente de la cola), para que no se note al empezar.
pub fn preparar(entrada: u32, salida: u32, fase: Fase) {
    if entrada != salida {
        diseno(entrada, salida, fase);
    }
}

/// Producto escalar con cuatro acumuladores (vectorizable).
#[inline]
fn producto(x: &[f64], h: &[f64]) -> f64 {
    let mut s = [0.0f64; ACUMULADORES];
    for (a, b) in x.chunks_exact(ACUMULADORES).zip(h.chunks_exact(ACUMULADORES)) {
        s[0] += a[0] * b[0];
        s[1] += a[1] * b[1];
        s[2] += a[2] * b[2];
        s[3] += a[3] * b[3];
    }
    let resto = x.len() / ACUMULADORES * ACUMULADORES;
    let mut r = 0.0;
    for (a, b) in x[resto..].iter().zip(&h[resto..]) {
        r += a * b;
    }
    (s[0] + s[1]) + (s[2] + s[3]) + r
}

pub struct Remuestreador {
    entrada: u32,
    salida: u32,
    canales: usize,
    fase_filtro: Fase,
    d: Arc<Diseno>,
    /// Frames de entrada pendientes, un vector por canal: historia
    /// (`tomas - 1`) y lo nuevo.
    tampon: Vec<Vec<f64>>,
    /// Frame de `tampon` más reciente que usa la próxima muestra de salida.
    base: usize,
    fase: usize,
    /// Posición inicial (retardo del filtro compensado).
    base0: usize,
    fase0: usize,
    frames_entrada: u64,
    frames_salida: u64,
}

impl Remuestreador {
    pub fn new(entrada: u32, salida: u32, canales: u16) -> Self {
        Self::con_fase(entrada, salida, canales, Fase::default())
    }

    pub fn con_fase(entrada: u32, salida: u32, canales: u16, fase: Fase) -> Self {
        let d = diseno(entrada, salida, fase);
        let (base0, fase0) = (d.tomas - 1 + d.retardo / d.l, d.retardo % d.l);
        let mut r = Remuestreador {
            entrada,
            salida,
            canales: canales.max(1) as usize,
            fase_filtro: fase,
            d,
            tampon: Vec::new(),
            base: base0,
            fase: fase0,
            base0,
            fase0,
            frames_entrada: 0,
            frames_salida: 0,
        };
        r.reiniciar();
        r
    }

    /// ¿Sirve para esta conversión?
    pub fn es(&self, entrada: u32, salida: u32, canales: u16, fase: Fase) -> bool {
        self.entrada == entrada && self.salida == salida && self.canales == canales.max(1) as usize && self.fase_filtro == fase
    }

    pub fn info(&self) -> InfoRemuestreo {
        InfoRemuestreo {
            entrada: self.entrada,
            salida: self.salida,
            coeficientes: self.d.tomas,
            rechazo_db: RECHAZO_DB,
            banda_hz: self.d.banda_hz,
            fase: self.fase_filtro,
            retardo_ms: self.d.retardo as f64 / (self.d.l as f64 * self.entrada as f64) * MS_POR_SEGUNDO,
            preeco_db: self.d.preeco_db,
        }
    }

    /// Olvida la señal anterior (búsquedas y saltos).
    pub fn reiniciar(&mut self) {
        self.tampon = vec![vec![0.0; self.d.tomas - 1]; self.canales];
        self.base = self.base0;
        self.fase = self.fase0;
        self.frames_entrada = 0;
        self.frames_salida = 0;
    }

    /// Frames de salida que faltan por entregar de lo ya recibido.
    pub fn pendientes(&self) -> u64 {
        self.esperados().saturating_sub(self.frames_salida)
    }

    fn esperados(&self) -> u64 {
        (self.frames_entrada * self.d.l as u64).div_ceil(self.d.m as u64)
    }

    /// Convierte `entrada` (intercalada) y añade el resultado a `salida`.
    pub fn procesar(&mut self, entrada: &[f64], salida: &mut Vec<f64>) {
        debug_assert_eq!(entrada.len() % self.canales, 0);
        self.frames_entrada += (entrada.len() / self.canales) as u64;
        for (c, t) in self.tampon.iter_mut().enumerate() {
            // `skip` y no `[c..]`: la entrada puede venir vacía (la etapa
            // anterior aún no entregó nada por su retardo).
            t.extend(entrada.iter().skip(c).step_by(self.canales));
        }
        self.producir(salida, u64::MAX);
    }

    fn producir(&mut self, salida: &mut Vec<f64>, limite: u64) {
        let d = &*self.d;
        let t = d.tomas;
        let disponibles = self.tampon[0].len();
        let antes = salida.len();
        let previstos = ((disponibles.saturating_sub(self.base) as u64 * d.l as u64) / d.m as u64 + 1)
            .min(limite.saturating_sub(self.frames_salida));
        salida.reserve(previstos as usize * self.canales);
        while self.base < disponibles && self.frames_salida < limite {
            let h = &d.coef[self.fase * t..(self.fase + 1) * t];
            let desde = self.base + 1 - t;
            for canal in &self.tampon {
                salida.push(producto(&canal[desde..self.base + 1], h));
            }
            self.frames_salida += 1;
            self.fase += d.m;
            self.base += self.fase / d.l;
            self.fase %= d.l;
        }
        debug_assert_eq!((salida.len() - antes) % self.canales, 0);
        // Conservar solo la historia que aún hace falta.
        let sobran = (self.base + 1).saturating_sub(t).min(disponibles);
        if sobran > 0 {
            for canal in &mut self.tampon {
                canal.drain(..sobran);
            }
            self.base -= sobran;
        }
    }

    /// Entrega la cola (lo que el retardo del filtro aún retenía) y deja el
    /// remuestreador listo para una señal nueva.
    pub fn terminar(&mut self, salida: &mut Vec<f64>) {
        let esperados = self.esperados();
        while self.frames_salida < esperados {
            for canal in &mut self.tampon {
                canal.resize(canal.len() + RELLENO_COLA, 0.0);
            }
            self.producir(salida, esperados);
        }
        self.reiniciar();
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::f64::consts::PI;

    const FASES: [Fase; 3] = [Fase::Lineal, Fase::Intermedia, Fase::Minima];

    fn tono(hz: f64, fs: u32, n: usize, amplitud: f64) -> Vec<f64> {
        (0..n)
            .flat_map(|i| {
                let v = amplitud * (2.0 * PI * hz * i as f64 / fs as f64).sin();
                [v, -v]
            })
            .collect()
    }

    fn convertir(entrada: u32, salida: u32, fase: Fase, x: &[f64], bloque: usize) -> Vec<f64> {
        let mut r = Remuestreador::con_fase(entrada, salida, 2, fase);
        let mut y = Vec::new();
        for trozo in x.chunks(bloque * 2) {
            r.procesar(trozo, &mut y);
        }
        r.terminar(&mut y);
        y
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-300).log10()
    }

    /// Error RMS frente al tono ideal, lejos de los extremos.
    fn error_db(y: &[f64], hz: f64, fs: u32, amplitud: f64) -> f64 {
        let frames = y.len() / 2;
        let (desde, hasta) = (frames / 4, frames * 3 / 4);
        let mut e = 0.0;
        for i in desde..hasta {
            let ideal = amplitud * (2.0 * PI * hz * i as f64 / fs as f64).sin();
            e += (y[2 * i] - ideal).powi(2) + (y[2 * i + 1] + ideal).powi(2);
        }
        db((e / (2 * (hasta - desde)) as f64).sqrt())
    }

    /// Ajuste por mínimos cuadrados de un tono de `hz` al canal izquierdo
    /// (lejos de los extremos): amplitud, fase y residuo RMS (ruido y
    /// distorsión), en dB respecto a la amplitud.
    fn ajuste(y: &[f64], hz: f64, fs: u32) -> (f64, f64, f64) {
        let frames = y.len() / 2;
        let (desde, hasta) = (frames / 4, frames * 3 / 4);
        let w = 2.0 * PI * hz / fs as f64;
        let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in desde..hasta {
            let (s, c) = (w * i as f64).sin_cos();
            ss += s * s;
            sc += s * c;
            cc += c * c;
            ys += y[2 * i] * s;
            yc += y[2 * i] * c;
        }
        let det = ss * cc - sc * sc;
        let a = (ys * cc - yc * sc) / det;
        let b = (yc * ss - ys * sc) / det;
        let mut e = 0.0;
        for i in desde..hasta {
            let (s, c) = (w * i as f64).sin_cos();
            e += (y[2 * i] - a * s - b * c).powi(2);
        }
        let amplitud = a.hypot(b);
        let residuo = (e / (hasta - desde) as f64).sqrt() / (amplitud / 2f64.sqrt());
        (amplitud, b.atan2(a), db(residuo))
    }

    #[test]
    fn duracion_exacta_y_sin_depender_del_troceo() {
        for fase in FASES {
            for (fe, fs) in [(96_000, 44_100), (48_000, 44_100), (88_200, 44_100), (192_000, 44_100), (44_100, 48_000), (44_100, 96_000)] {
                let n = 30_011;
                let x = tono(997.0, fe, n, 0.5);
                let a = convertir(fe, fs, fase, &x, 4096);
                let b = convertir(fe, fs, fase, &x, 577);
                let esperados = (n as u64 * fs as u64).div_ceil(fe as u64) as usize;
                assert_eq!(a.len() / 2, esperados, "{fase:?} {fe}→{fs}");
                assert_eq!(a, b, "{fase:?} {fe}→{fs}: el resultado depende del tamaño de bloque");
            }
        }
    }

    #[test]
    fn fase_lineal_alineada_y_sin_error_medible() {
        // El error incluye ganancia, fase (retardo compensado) y distorsión.
        for (fe, fs) in [(96_000, 44_100), (48_000, 44_100), (88_200, 44_100), (192_000, 44_100), (176_400, 44_100), (44_100, 48_000)] {
            for hz in [100.0, 997.0, 10_007.0, 20_000.0] {
                let x = tono(hz, fe, fe as usize / 2, 0.5);
                let y = convertir(fe, fs, Fase::Lineal, &x, 4096);
                let e = error_db(&y, hz, fs, 0.5);
                assert!(e < -140.0, "{fe}→{fs} a {hz} Hz: error {e:.1} dB");
            }
        }
    }

    #[test]
    fn todas_las_fases_planas_y_limpias_en_la_banda_de_paso() {
        for fase in [Fase::Intermedia, Fase::Minima] {
            for (fe, fs) in [(96_000, 44_100), (48_000, 44_100), (192_000, 44_100), (44_100, 48_000), (44_100, 96_000), (88_200, 48_000)] {
                for hz in [100.0, 997.0, 10_007.0, 20_000.0] {
                    let x = tono(hz, fe, fe as usize / 2, 0.5);
                    let y = convertir(fe, fs, fase, &x, 4096);
                    let (amplitud, _, residuo) = ajuste(&y, hz, fs);
                    let ganancia = db(amplitud / 0.5);
                    assert!(ganancia.abs() < 1e-5, "{fase:?} {fe}→{fs} a {hz} Hz: ganancia {ganancia:.2e} dB");
                    assert!(residuo < -140.0, "{fase:?} {fe}→{fs} a {hz} Hz: residuo {residuo:.1} dB");
                }
            }
        }
    }

    #[test]
    fn el_retardo_compensado_alinea_los_graves() {
        // En fase mínima el retardo depende de la frecuencia; se compensa el
        // de los graves: un tono de 1 kHz sale alineado (< 1/50 de muestra).
        for fase in FASES {
            for (fe, fs) in [(96_000, 44_100), (44_100, 96_000), (48_000, 44_100)] {
                let x = tono(1000.0, fe, fe as usize / 2, 0.5);
                let y = convertir(fe, fs, fase, &x, 4096);
                let (_, desfase, _) = ajuste(&y, 1000.0, fs);
                let muestras = desfase.abs() / (2.0 * PI * 1000.0 / fs as f64);
                assert!(muestras < 0.02, "{fase:?} {fe}→{fs}: desfase de {muestras:.3} muestras");
            }
        }
    }

    #[test]
    fn lo_que_no_cabe_en_la_salida_se_elimina_sin_aliasing() {
        // Tonos por encima de Nyquist de la salida: no debe quedar nada.
        for fase in FASES {
            for (fe, fs, hz) in [(96_000, 44_100, 22_100.0), (96_000, 44_100, 30_000.0), (96_000, 44_100, 43_100.0), (192_000, 44_100, 60_000.0), (48_000, 44_100, 22_500.0), (192_000, 88_200, 44_200.0)] {
                let x = tono(hz, fe, fe as usize / 2, 0.5);
                let y = convertir(fe, fs, fase, &x, 4096);
                let frames = y.len() / 2;
                let rms = (y[frames / 2..frames * 3 / 2].iter().map(|v| v * v).sum::<f64>() / frames as f64).sqrt();
                assert!(db(rms / 0.3536) < -165.0, "{fase:?} {fe}→{fs} a {hz} Hz: quedan {:.1} dB", db(rms / 0.3536));
            }
        }
    }

    #[test]
    fn sin_preeco_en_fase_minima() {
        let info = |fase| Remuestreador::con_fase(96_000, 44_100, 2, fase).info();
        let (l, i, m) = (info(Fase::Lineal), info(Fase::Intermedia), info(Fase::Minima));
        // Lineal: una parte apreciable de la energía llega antes del golpe.
        assert!(l.preeco_db > -25.0, "{l:?}");
        assert!(i.preeco_db < l.preeco_db - 20.0, "{i:?}");
        assert!(m.preeco_db < -80.0, "{m:?}");
        // Y casi sin retardo.
        assert!(m.retardo_ms < 0.5 && l.retardo_ms > 5.0, "{l:?} {m:?}");
    }

    #[test]
    fn continua_y_gapless() {
        for fase in FASES {
            // Ganancia exacta en continua.
            let x = vec![0.25; 2 * 40_000];
            let y = convertir(96_000, 44_100, fase, &x, 1000);
            let centro = &y[y.len() / 4..y.len() * 3 / 4];
            assert!(centro.iter().all(|v| (v - 0.25).abs() < 1e-9), "{fase:?}");
            // Dos pistas seguidas sin reiniciar dan lo mismo que una sola.
            let x = tono(441.0, 96_000, 50_000, 0.5);
            let entera = convertir(96_000, 44_100, fase, &x, 4096);
            let mut r = Remuestreador::con_fase(96_000, 44_100, 2, fase);
            let mut y = Vec::new();
            r.procesar(&x[..2 * 23_333], &mut y);
            r.procesar(&x[2 * 23_333..], &mut y);
            r.terminar(&mut y);
            assert_eq!(y, entera, "{fase:?}");
        }
    }
}

