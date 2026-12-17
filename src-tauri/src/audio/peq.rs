//! Ecualizador paramétrico (§5): filtros de variables de estado con
//! integración trapezoidal (TPT, formulación de Simper) y coeficientes
//! *matched* al prototipo analógico, todo en `f64`.
//!
//! Diseño de cada banda:
//!
//! 1. Los polos del prototipo analógico se llevan al plano z con `z = e^{sT}`
//!    (invariancia al impulso, como en Vicanek 2016), no con la transformada
//!    bilineal: no hay *cramping* del ancho de banda cerca de Nyquist.
//! 2. El numerador se ajusta a la **magnitud** del prototipo por mínimos
//!    cuadrados sobre la banda de audio, con la ganancia en continua exacta.
//!    Con los polos fijos, `|N|²` es lineal en sus incógnitas, así que el
//!    ajuste es un sistema de 2×2 de forma cerrada (sin iteraciones).
//! 3. El resultado se expresa directamente en los parámetros del SVF
//!    (`g`, `k` para los polos; `m0`, `m1`, `m2` para los ceros), sin pasar
//!    por los cinco coeficientes del biquad ni por sus cancelaciones.
//!
//! Los polos siempre se colocan en el lado «cómodo» del prototipo (el de
//! frecuencia más baja y Q más alto) y la otra mitad de los casos se obtiene
//! invirtiendo el filtro, que es de fase mínima. Así realce y corte son
//! exactamente simétricos: una banda de +6 dB seguida de la misma a −6 dB da
//! respuesta plana.
//!
//! Con todas las bandas en 0 dB y el preamp en 0 el procesador se declara
//! plano y el motor no lo ejecuta: la ruta vuelve a ser bit-perfect.

use std::f64::consts::PI;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::grafica::{self, Convolucion, Curva, Fir, Grafica};
use super::{rejilla_audible, AUDIBLE_DESDE_HZ, AUDIBLE_HASTA_HZ, DB_AMPLITUD, DB_POTENCIA};

pub const FRECUENCIA_MIN: f64 = 10.0;
pub const FRECUENCIA_MAX: f64 = 24_000.0;
pub const GANANCIA_MAX: f64 = 30.0;
pub const Q_MIN: f64 = 0.1;
pub const Q_MAX: f64 = 30.0;
/// Puntos que se guardan, como mucho, de una medida de auriculares.
pub const MEDIDA_PUNTOS_MAX: usize = 4096;
pub const BANDAS_MAX: usize = 32;
const FRECUENCIA_PREDETERMINADA_HZ: f64 = 1000.0;
const Q_PREDETERMINADA: f64 = 0.707;
const LIMITE_MEDIDA_DB: f64 = 400.0;

/// Duración de las transiciones de parámetros.
const SUAVIZADO_S: f64 = 0.015;
/// Cada cuántas muestras se recalcula el diseño durante una transición; entre
/// dos diseños los coeficientes del SVF se interpolan muestra a muestra.
const TRAMO: usize = 16;
/// Puntos de la rejilla logarítmica del ajuste de magnitud.
const PUNTOS: usize = 32;
const AJUSTE_DESDE: f64 = 20.0;
const AJUSTE_HASTA: f64 = 22_000.0;
/// Fundido al poner, quitar o cambiar la curva gráfica en marcha.
const FUNDIDO_GRAFICA_S: f64 = 0.05;
/// Fundido entre «con EQ» y «sin EQ» en la comparación A/B: corto para que
/// el cambio sea inmediato al oído (la memoria auditiva de timbre dura
/// segundos) y sin clics.
const FUNDIDO_AB_S: f64 = 0.04;
/// Rampa de las ganancias de igualación cuando cambian (pista nueva, medida
/// que llega, EQ que se edita).
const RAMPA_IGUALACION_S: f64 = 0.05;
/// Entrada reciente que se guarda para arrancar el perfil B de una
/// comparación (como mínimo; si el FIR de la curva es más largo, su longitud).
const CALENTAR_B_S: f64 = 0.1;

/// RBJ: A = 10^(dB/40); las esquinas de una banda están en f0·A^(±1/2),
/// es decir, 10^(dB/80).
pub(crate) const DB_A: f64 = 40.0;
pub(crate) const DB_RAIZ_A: f64 = 80.0;
/// Fracciones de fs: lo más alto de una banda, de las rejillas de
/// comparación y casi Nyquist (las curvas completas).
const BANDA_MAX_FS: f64 = 0.49;
const REJILLA_MAX_FS: f64 = 0.45;
const CASI_NYQUIST: f64 = 0.499;
/// Medida de los auriculares: se iguala a 0 dB en 1 kHz, y se dibuja solo
/// dentro de lo medido (con un margen de una milésima).
const REFERENCIA_MEDIDA_HZ: f64 = 1000.0;
const MEDIDA_DESDE: f64 = 0.999;
const MEDIDA_HASTA: f64 = 1.001;
/// Asentamiento: diez constantes de tiempo del filtro más lento, más la
/// longitud del FIR de la curva gráfica.
const CONSTANTES_ASENTAMIENTO: f64 = 10.0;
const FIR_ASENTAMIENTO_S: f64 = 0.4;
/// Nivel medio de la EQ: de 100 Hz a 8 kHz en 96 pasos.
const NIVEL_DESDE_HZ: f64 = 100.0;
const NIVEL_HASTA_HZ: f64 = 8_000.0;
const NIVEL_PASOS: usize = 96;
/// Pasos de las rejillas de 20 Hz a 20 kHz (sonoridad estimada y peor
/// desviación).
const AUDIBLE_PASOS: usize = 240;
/// Mayor realce: de 10 Hz a lo más alto en 480 pasos.
const REALCE_PASOS: usize = 480;
/// Desviación de una banda frente a la analógica: de 10 Hz a 20 kHz en 600 pasos.
const DESVIACION_PASOS: usize = 600;
/// Suelo de las raíces del ajuste de magnitud (sin raíces de negativos).
const PISO_RAIZ: f64 = 1e-12;
/// Ángulo de los polos complejos, como mucho esta fracción de π.
const BETA_MAX: f64 = 0.999;
/// Frecuencia y canales con los que nace un PEQ (antes de saber la pista).
const FS_INICIAL: u32 = crate::FRECUENCIA_POR_DEFECTO;
const CANALES_INICIALES: u16 = super::formato::CANALES_POR_DEFECTO;
/// Registros de control: FTZ (bit 15) y DAZ (bit 6) del MXCSR de SSE; FZ
/// (bit 24) del FPCR de ARM.
#[cfg(target_arch = "x86_64")]
const MXCSR_FTZ_DAZ: u32 = (1 << 15) | (1 << 6);
#[cfg(target_arch = "aarch64")]
const FPCR_FZ: u64 = 1 << 24;

/// Qué suena en la comparación A/B: el perfil A (el PEQ, el que se edita)
/// o el B (otro perfil, o la fuente sin EQ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lado {
    A,
    B,
}

/// Comparación A/B con el volumen igualado: qué lado suena y la ganancia de
/// cada uno (dB, la de A sobre la salida normal del PEQ, la de B sobre la
/// salida de su perfil o, sin perfil B, sobre la fuente). El motor las
/// calcula para que los dos tengan la misma sonoridad (EBU R128).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Igualacion {
    pub lado: Lado,
    pub a_db: f64,
    pub b_db: f64,
}

/// Valor que va hacia un destino en línea recta, muestra a muestra.
#[derive(Debug, Clone, Copy)]
struct Rampa {
    valor: f64,
    destino: f64,
    paso: f64,
    restantes: u32,
}

impl Rampa {
    fn fija(v: f64) -> Self {
        Rampa { valor: v, destino: v, paso: 0.0, restantes: 0 }
    }

    fn ir(&mut self, destino: f64, muestras: u32) {
        if destino == self.destino && (self.restantes > 0 || self.valor == destino) {
            return;
        }
        self.destino = destino;
        if muestras == 0 || destino == self.valor {
            self.saltar();
        } else {
            self.restantes = muestras;
            self.paso = (destino - self.valor) / muestras as f64;
        }
    }

    fn saltar(&mut self) {
        self.valor = self.destino;
        self.restantes = 0;
    }

    fn quieta(&self) -> bool {
        self.restantes == 0
    }

    /// La misma rampa vista desde el otro extremo (`1 − x`): al intercambiar
    /// A y B la mezcla sigue exactamente donde estaba.
    fn espejo(&self) -> Rampa {
        Rampa { valor: 1.0 - self.valor, destino: 1.0 - self.destino, paso: -self.paso, restantes: self.restantes }
    }

    #[inline]
    fn avanzar(&mut self) -> f64 {
        if self.restantes > 0 {
            self.restantes -= 1;
            self.valor = if self.restantes == 0 { self.destino } else { self.valor + self.paso };
        }
        self.valor
    }
}

/// Estado de la comparación A/B dentro del procesador. Mientras dura, los
/// dos lados se procesan siempre aunque suene uno solo (así cambiar es
/// instantáneo y sin transitorios) y la salida es la mezcla de los dos.
struct Comparacion {
    activa: bool,
    /// 0 = A, 1 = B (fundido de coseno entre los dos).
    mezcla: Rampa,
    a: Rampa,
    b: Rampa,
    /// Copia de la entrada del bloque que se procesa: el lado B.
    tampon: Vec<f64>,
    /// Procesador del perfil B (`None`: B es la fuente sin EQ).
    otro: Option<Box<Peq>>,
}

impl Comparacion {
    fn new() -> Self {
        Comparacion {
            activa: false,
            mezcla: Rampa::fija(0.0),
            a: Rampa::fija(1.0),
            b: Rampa::fija(1.0),
            tampon: Vec::new(),
            otro: None,
        }
    }

    /// ¿Cambia algo la salida del PEQ? (si no, ni se copia la entrada)
    fn en_uso(&self) -> bool {
        self.activa || !(self.mezcla.quieta() && self.mezcla.valor == 0.0 && self.a.quieta() && self.a.valor == 1.0)
    }

    /// ¿Se oye el lado B (o se está fundiendo hacia él o desde él)?
    fn oye_b(&self) -> bool {
        self.mezcla.valor > 0.0 || !self.mezcla.quieta()
    }

    fn oye_a(&self) -> bool {
        self.mezcla.valor < 1.0 || !self.mezcla.quieta()
    }
}

/// Anillo con las últimas muestras (intercaladas).
#[derive(Default)]
struct Anillo {
    datos: Vec<f64>,
    pos: usize,
    lleno: bool,
}

impl Anillo {
    fn new(muestras: usize) -> Self {
        Anillo { datos: vec![0.0; muestras], pos: 0, lleno: false }
    }

    fn guardar(&mut self, muestras: &[f64]) {
        let n = self.datos.len();
        if n == 0 {
            return;
        }
        let mut resto = if muestras.len() > n { &muestras[muestras.len() - n..] } else { muestras };
        while !resto.is_empty() {
            let k = resto.len().min(n - self.pos);
            self.datos[self.pos..self.pos + k].copy_from_slice(&resto[..k]);
            resto = &resto[k..];
            self.pos += k;
            if self.pos == n {
                self.pos = 0;
                self.lleno = true;
            }
        }
    }

    /// Lo guardado, de lo más antiguo a lo más reciente.
    fn copiar_en(&self, t: &mut Vec<f64>) {
        t.clear();
        if self.lleno {
            t.extend_from_slice(&self.datos[self.pos..]);
        }
        t.extend_from_slice(&self.datos[..self.pos]);
    }

    fn vaciar(&mut self) {
        self.pos = 0;
        self.lleno = false;
        self.datos.fill(0.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tipo {
    /// Campana (*peaking*).
    #[serde(rename = "PK")]
    Campana,
    /// *Shelf* de graves con Q.
    #[serde(rename = "LSQ")]
    Graves,
    /// *Shelf* de agudos con Q.
    #[serde(rename = "HSQ")]
    Agudos,
}

/// Cómo se convierten las bandas en filtros digitales.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filtros {
    /// *Matched*: la respuesta sigue la curva analógica hasta Nyquist (la
    /// que describe el perfil).
    #[default]
    Analogicos,
    /// Biquads del *Audio EQ Cookbook* (transformada bilineal), como
    /// Poweramp y Equalizer APO: a 44.1/48 kHz las bandas de agudos se
    /// estrechan y cambian de nivel cerca de Nyquist. Sirve para que un
    /// perfil afinado a oído en esos programas suene igual.
    Cookbook,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Banda {
    /// Identificador estable: permite quitar o reordenar bandas sin que las
    /// demás cambien de filtro.
    pub id: u32,
    pub tipo: Tipo,
    pub frecuencia: f64,
    pub ganancia_db: f64,
    pub q: f64,
    #[serde(default = "verdadero")]
    pub activa: bool,
}

fn verdadero() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub activado: bool,
    pub preamp_db: f64,
    /// Preamp calculado a partir del realce máximo de la curva.
    #[serde(default)]
    pub preamp_auto: bool,
    pub bandas: Vec<Banda>,
    /// Curva gráfica (perfil `GraphicEQ`), aplicada con un FIR de fase
    /// mínima después de las bandas.
    #[serde(default)]
    pub grafica: Option<Grafica>,
    /// Respuesta en frecuencia medida de los auriculares que se ecualizan.
    /// Solo se dibuja (original y con la EQ aplicada); no toca la señal.
    #[serde(default)]
    pub medida: Option<Medida>,
    /// Diseño de los filtros de las bandas.
    #[serde(default)]
    pub filtros: Filtros,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Medida {
    /// Nombre del archivo de origen.
    #[serde(default)]
    pub nombre: String,
    /// Pares (frecuencia en Hz, nivel en dB), ordenados por frecuencia.
    pub puntos: Vec<[f64; 2]>,
    #[serde(default = "verdadero")]
    pub visible: bool,
}

impl Medida {
    pub fn saneada(mut self) -> Self {
        self.puntos.retain(|p| p[0].is_finite() && p[1].is_finite() && p[0] > 0.0 && p[1].abs() < LIMITE_MEDIDA_DB);
        self.puntos.sort_by(|a, b| a[0].total_cmp(&b[0]));
        self.puntos.dedup_by(|a, b| a[0] == b[0]);
        if self.puntos.len() > MEDIDA_PUNTOS_MAX {
            let paso = self.puntos.len().div_ceil(MEDIDA_PUNTOS_MAX);
            self.puntos = self.puntos.iter().step_by(paso).copied().collect();
        }
        self
    }

    /// La medida y la medida con `eq_db` sumada, en las frecuencias pedidas,
    /// las dos con 0 dB a 1 kHz (como se suelen comparar las respuestas).
    /// Fuera del rango medido, `None`.
    pub fn curvas(&self, frecuencias: &[f64], eq_db: &[f64]) -> (Vec<Option<f64>>, Vec<Option<f64>>) {
        let (Some(primera), Some(ultima)) = (self.puntos.first(), self.puntos.last()) else {
            return (vec![None; frecuencias.len()], vec![None; frecuencias.len()]);
        };
        let curva = Curva::new(&self.puntos);
        let referencia = REFERENCIA_MEDIDA_HZ.clamp(primera[0], ultima[0]);
        let eq_ref = {
            // Ganancia de la EQ en la referencia, interpolada en la rejilla.
            let i = frecuencias.partition_point(|&f| f < referencia).min(frecuencias.len().saturating_sub(1));
            eq_db.get(i).copied().unwrap_or(0.0)
        };
        let base = curva.db(referencia);
        let dentro = |f: f64| f >= primera[0] * MEDIDA_DESDE && f <= ultima[0] * MEDIDA_HASTA;
        let original = frecuencias.iter().map(|&f| dentro(f).then(|| curva.db(f) - base)).collect();
        let con_eq = frecuencias
            .iter()
            .zip(eq_db)
            .map(|(&f, e)| dentro(f).then(|| curva.db(f) - base + e - eq_ref))
            .collect();
        (original, con_eq)
    }
}
impl Default for Config {
    fn default() -> Self {
        Config { activado: true, preamp_db: 0.0, preamp_auto: true, bandas: Vec::new(), grafica: None, medida: None, filtros: Default::default() }
    }
}

impl Config {
    /// Lleva todos los valores a rangos válidos (la configuración llega de la
    /// interfaz o de un archivo).
    pub fn saneada(mut self) -> Self {
        let limpio = |v: f64, min: f64, max: f64, def: f64| if v.is_finite() { v.clamp(min, max) } else { def };
        self.preamp_db = limpio(self.preamp_db, -GANANCIA_MAX, GANANCIA_MAX, 0.0);
        self.bandas.truncate(BANDAS_MAX);
        let mut vistos = Vec::with_capacity(self.bandas.len());
        for b in &mut self.bandas {
            b.frecuencia = limpio(b.frecuencia, FRECUENCIA_MIN, FRECUENCIA_MAX, FRECUENCIA_PREDETERMINADA_HZ);
            b.ganancia_db = limpio(b.ganancia_db, -GANANCIA_MAX, GANANCIA_MAX, 0.0);
            b.q = limpio(b.q, Q_MIN, Q_MAX, Q_PREDETERMINADA);
            while vistos.contains(&b.id) {
                b.id = b.id.wrapping_add(1);
            }
            vistos.push(b.id);
        }
        self.grafica = self.grafica.map(Grafica::saneada).filter(|g| !g.puntos.is_empty());
        self.medida = self.medida.map(Medida::saneada).filter(|m| m.puntos.len() >= 2);
        self
    }

    /// Curva gráfica que suena (activa y no plana).
    pub fn grafica_efectiva(&self) -> Option<&Grafica> {
        self.grafica.as_ref().filter(|g| self.activado && !g.plana())
    }

    fn fir(&self, fs: f64) -> Option<Arc<Fir>> {
        self.grafica_efectiva().map(|g| g.fir(fs))
    }

    fn ganancia_efectiva(&self, b: &Banda) -> f64 {
        if self.activado && b.activa { b.ganancia_db } else { 0.0 }
    }

    /// Preamp sin saber qué pista suena: el manual o, con «Auto», la cota
    /// conservadora (menos el mayor realce de la curva). El automático de
    /// verdad se mide por pista con el pico real después del PEQ
    /// (`pico.rs`) y se aplica con `Peq::fijar_preamp_auto`; esta cota solo
    /// se usa mientras no hay medida.
    pub fn preamp_efectivo(&self, frecuencia_muestreo: f64) -> f64 {
        self.preamp_con(frecuencia_muestreo, None)
    }

    /// Preamp que se aplica con `auto_db` como valor medido del automático.
    pub fn preamp_con(&self, frecuencia_muestreo: f64, auto_db: Option<f64>) -> f64 {
        if !self.activado || self.plana() {
            0.0
        } else if self.preamp_auto {
            // `+ 0.0` evita el cero negativo cuando no hay realce.
            auto_db.unwrap_or_else(|| -self.realce_maximo(frecuencia_muestreo)) + 0.0
        } else {
            self.preamp_db
        }
    }

    /// Tiempo que tarda en apagarse la respuesta del filtro más lento (diez
    /// constantes de tiempo, más la longitud del FIR), en segundos. Sirve
    /// para analizar una pista por trozos: antes de cada trozo se procesa
    /// este tiempo para que los filtros estén en su estado real.
    pub fn asentamiento_s(&self) -> f64 {
        let mut tau: f64 = 0.0;
        for b in self.bandas.iter().filter(|b| self.ganancia_efectiva(b) != 0.0) {
            let p = Prototipo::new(b.tipo, b.frecuencia, self.ganancia_efectiva(b), b.q);
            // Con la inversión del corte, los polos pueden ser los ceros del
            // prototipo: se toma el más lento de los dos.
            tau = tau.max(2.0 * p.qp / p.wp).max(2.0 * p.qz / p.wz);
        }
        let fir = if self.grafica_efectiva().is_some() { FIR_ASENTAMIENTO_S } else { 0.0 };
        CONSTANTES_ASENTAMIENTO * tau + fir
    }

    /// ¿La configuración deja la señal intacta? (bypass bit-perfect)
    pub fn plana(&self) -> bool {
        !self.activado
            || (self.bandas.iter().all(|b| !b.activa || b.ganancia_db == 0.0)
                && self.grafica_efectiva().is_none()
                && (self.preamp_auto || self.preamp_db == 0.0))
    }

    pub fn bandas_activas(&self) -> usize {
        if !self.activado {
            return 0;
        }
        self.bandas.iter().filter(|b| b.activa && b.ganancia_db != 0.0).count()
    }

    fn disenos(&self, fs: f64) -> Vec<Diseno> {
        let rejilla = Rejilla::con(fs, self.filtros);
        self.bandas
            .iter()
            .filter(|b| self.ganancia_efectiva(b) != 0.0)
            .map(|b| Diseno::calcular(b.tipo, b.frecuencia, self.ganancia_efectiva(b), b.q, &rejilla))
            .collect()
    }

    /// Respuesta real del filtro digital (sin preamp), en dB, en cada
    /// frecuencia pedida.
    pub fn respuesta_db(&self, fs: f64, frecuencias: &[f64]) -> Vec<f64> {
        let d = self.disenos(fs);
        let fir = self.fir(fs);
        frecuencias
            .iter()
            .map(|&f| d.iter().map(|d| DB_POTENCIA * d.magnitud2(f, fs).log10()).sum::<f64>() + fir.as_ref().map_or(0.0, |h| h.db(f)))
            .collect()
    }

    /// Respuesta real del FIR de la curva gráfica (con su propio estado de
    /// activación, aunque el PEQ entero esté apagado), en dB.
    pub fn curva_grafica(&self, fs: f64, frecuencias: &[f64]) -> Option<Vec<f64>> {
        let g = self.grafica.as_ref().filter(|g| !g.plana())?;
        let fir = g.fir(fs);
        Some(frecuencias.iter().map(|&f| fir.db(f)).collect())
    }

    /// Curvas para la interfaz, en dB: una por banda (con su propia ganancia
    /// si está activada, aunque el PEQ entero esté apagado) y la suma, que
    /// incluye la curva gráfica.
    pub fn curvas(&self, fs: f64, frecuencias: &[f64]) -> (Vec<Vec<f64>>, Vec<f64>) {
        let rejilla = Rejilla::con(fs, self.filtros);
        let mut total = vec![0.0; frecuencias.len()];
        let bandas = self
            .bandas
            .iter()
            .map(|b| {
                if !b.activa || b.ganancia_db == 0.0 {
                    return vec![0.0; frecuencias.len()];
                }
                let d = Diseno::calcular(b.tipo, b.frecuencia, b.ganancia_db, b.q, &rejilla);
                let curva: Vec<f64> = frecuencias.iter().map(|&f| DB_POTENCIA * d.magnitud2(f, fs).log10()).collect();
                for (t, c) in total.iter_mut().zip(&curva) {
                    *t += c;
                }
                curva
            })
            .collect();
        if let Some(g) = self.curva_grafica(fs, frecuencias) {
            for (t, c) in total.iter_mut().zip(&g) {
                *t += c;
            }
        }
        (bandas, total)
    }

    /// Nivel de escucha que deja el PEQ, en dB: media de la ganancia total
    /// (preamp incluido) entre 100 Hz y 8 kHz en escala logarítmica, donde
    /// está casi toda la sonoridad. Apagado o plano vale 0. Sirve para avisar
    /// antes de un salto brusco de volumen.
    pub fn nivel_db(&self, fs: f64) -> f64 {
        self.nivel_db_con(fs, None)
    }

    /// Igual, con `auto_db` como preamp automático medido.
    pub fn nivel_db_con(&self, fs: f64, auto_db: Option<f64>) -> f64 {
        if !self.activado {
            return 0.0;
        }
        let hasta = NIVEL_HASTA_HZ.min(REJILLA_MAX_FS * fs);
        let f: Vec<f64> = (0..=NIVEL_PASOS).map(|i| NIVEL_DESDE_HZ * (hasta / NIVEL_DESDE_HZ).powf(i as f64 / NIVEL_PASOS as f64)).collect();
        let r = self.respuesta_db(fs, &f);
        r.iter().sum::<f64>() / r.len() as f64 + self.preamp_con(fs, auto_db)
    }

    /// Cuánto sube la EQ (sin preamp) la sonoridad de una música típica
    /// (ruido rosa, ponderación K de EBU R128), en dB. Es la estimación para
    /// igualar el volumen en la comparación A/B mientras no se ha medido la
    /// pista.
    pub fn sonoridad_estimada_db(&self, fs: f64) -> f64 {
        if self.plana() {
            return 0.0;
        }
        let hasta = AUDIBLE_HASTA_HZ.min(REJILLA_MAX_FS * fs);
        let f = rejilla_audible(hasta, AUDIBLE_PASOS);
        let r = self.respuesta_db(fs, &f);
        super::sonoridad::diferencia_estimada(fs, &f, &r)
    }

    /// ¿Puede beneficiarse del sobremuestreo? Solo con la EQ encendida, con
    /// algo que suene y con el diseño *matched*: el modo *Cookbook* imita a
    /// propósito la curva de Poweramp a la frecuencia de la pista.
    pub fn admite_sobremuestreo(&self) -> bool {
        self.activado && !self.plana() && self.filtros == Filtros::Analogicos
    }

    /// Mayor desviación (dB) de la curva de las bandas a `fs` frente a la
    /// analógica que describen, de 20 Hz a 20 kHz (o Nyquist). Es lo que el
    /// sobremuestreo automático intenta llevar por debajo de
    /// `cadena::OBJETIVO_DB`. La curva gráfica es un FIR diseñado a cada
    /// frecuencia y no se cuenta.
    pub fn desviacion_db(&self, fs: f64) -> f64 {
        let rejilla = Rejilla::new(fs);
        let bandas: Vec<(Diseno, Prototipo)> = self
            .bandas
            .iter()
            .filter(|b| self.ganancia_efectiva(b) != 0.0)
            .map(|b| {
                let g = self.ganancia_efectiva(b);
                (Diseno::calcular(b.tipo, b.frecuencia, g, b.q, &rejilla), Prototipo::new(b.tipo, b.frecuencia, g, b.q))
            })
            .collect();
        if bandas.is_empty() {
            return 0.0;
        }
        let hasta = AUDIBLE_HASTA_HZ.min(CASI_NYQUIST * fs);
        let mut puntos = rejilla_audible(hasta, AUDIBLE_PASOS);
        // Donde están las resonancias (centro y esquinas de cada banda).
        for b in self.bandas.iter().filter(|b| self.ganancia_efectiva(b) != 0.0) {
            let [centro, inferior, superior] = puntos_banda(b.frecuencia, b.q);
            let a = 10f64.powf(b.ganancia_db.abs() / DB_RAIZ_A);
            for f in [centro, inferior, superior, centro * a, centro / a] {
                if f > AUDIBLE_DESDE_HZ && f < hasta {
                    puntos.push(f);
                }
            }
        }
        puntos
            .iter()
            .map(|&f| {
                let w2 = (2.0 * PI * f) * (2.0 * PI * f);
                bandas.iter().map(|(d, p)| DB_POTENCIA * (d.magnitud2(f, fs) / p.magnitud2(w2)).log10()).sum::<f64>().abs()
            })
            .fold(0.0, f64::max)
    }

    /// Mayor realce de la curva completa entre 10 Hz y Nyquist (todas las
    /// bandas que admite el PEQ), en dB (≥ 0).
    pub fn realce_maximo(&self, fs: f64) -> f64 {
        let d = self.disenos(fs);
        let fir = self.fir(fs);
        if d.is_empty() && fir.is_none() {
            return 0.0;
        }
        let hasta = FRECUENCIA_MAX.min(CASI_NYQUIST * fs);
        let mut puntos: Vec<f64> =
            (0..=REALCE_PASOS).map(|i| FRECUENCIA_MIN * (hasta / FRECUENCIA_MIN).powf(i as f64 / REALCE_PASOS as f64)).collect();
        puntos.extend(self.bandas.iter().map(|b| b.frecuencia.min(hasta)));
        if let Some(g) = self.grafica_efectiva() {
            puntos.extend(g.puntos.iter().map(|p| p[0].clamp(FRECUENCIA_MIN, hasta)));
        }
        puntos
            .iter()
            .map(|&f| d.iter().map(|d| DB_POTENCIA * d.magnitud2(f, fs).log10()).sum::<f64>() + fir.as_ref().map_or(0.0, |h| h.db(f)))
            .fold(0.0, f64::max)
    }
}

/// Hace que el hilo actual trate los números denormales como cero (FTZ y
/// DAZ). Tras un silencio digital largo los estados de los filtros IIR y la
/// cola de la convolución decaen hasta valores denormales, que la CPU
/// procesa decenas de veces más despacio: sin esto, una pista que empieza
/// tras minutos de silencio puede quedarse sin búfer. Los valores afectados
/// están por debajo de 10⁻³⁰⁸ (−6000 dB): no cambia ni un bit audible, y la
/// ruta bit-perfect no pasa por coma flotante.
pub fn sin_denormales() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: solo lee y escribe el registro de control SSE del hilo
    // actual; FTZ (bit 15) y DAZ (bit 6) no afectan a nada fuera de él.
    unsafe {
        let mut mxcsr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut mxcsr, options(nostack));
        mxcsr |= MXCSR_FTZ_DAZ;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &mxcsr, options(nostack, readonly));
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: FZ (bit 24) del FPCR del hilo actual.
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack));
        fpcr |= FPCR_FZ;
        std::arch::asm!("msr fpcr, {}", in(reg) fpcr, options(nomem, nostack));
    }
}

/// Prototipo analógico de segundo orden:
/// `H(s) = g_inf · (s² + s·wz/qz + wz²) / (s² + s·wp/qp + wp²)`.
/// Son los prototipos del *Audio EQ Cookbook* (mismas definiciones de Q y
/// ganancia que Equalizer APO, AutoEq, etc.).
#[derive(Debug, Clone, Copy)]
struct Prototipo {
    g_inf: f64,
    wz: f64,
    qz: f64,
    wp: f64,
    qp: f64,
}

impl Prototipo {
    fn new(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64) -> Self {
        let a = 10f64.powf(ganancia_db / DB_A);
        let w0 = 2.0 * PI * frecuencia;
        match tipo {
            Tipo::Campana => Prototipo { g_inf: 1.0, wz: w0, qz: q / a, wp: w0, qp: q * a },
            Tipo::Graves => Prototipo { g_inf: 1.0, wz: w0 * a.sqrt(), qz: q, wp: w0 / a.sqrt(), qp: q },
            Tipo::Agudos => Prototipo { g_inf: a * a, wz: w0 / a.sqrt(), qz: q, wp: w0 * a.sqrt(), qp: q },
        }
    }

    fn continua2(&self) -> f64 {
        let h = self.g_inf * (self.wz * self.wz) / (self.wp * self.wp);
        h * h
    }

    /// |H(jw)|² con `w2 = w²`.
    #[inline]
    fn magnitud2(&self, w2: f64) -> f64 {
        let nz = self.wz * self.wz - w2;
        let np = self.wp * self.wp - w2;
        let n = nz * nz + w2 * (self.wz / self.qz) * (self.wz / self.qz);
        let d = np * np + w2 * (self.wp / self.qp) * (self.wp / self.qp);
        self.g_inf * self.g_inf * n / d
    }
}

/// Rejilla de frecuencias del ajuste para una frecuencia de muestreo, con las
/// tangentes ya calculadas.
#[derive(Debug, Clone)]
pub struct Rejilla {
    fs: f64,
    /// Biquads del *Cookbook* en vez del diseño *matched*.
    cookbook: bool,
    /// (w², tan²(w/2fs)) por punto.
    puntos: [(f64, f64); PUNTOS],
    hasta: f64,
}

impl Rejilla {
    pub fn new(fs: f64) -> Self {
        let hasta = AJUSTE_HASTA.min(BANDA_MAX_FS * fs);
        let mut puntos = [(0.0, 0.0); PUNTOS];
        for (i, p) in puntos.iter_mut().enumerate() {
            let f = AJUSTE_DESDE * (hasta / AJUSTE_DESDE).powf(i as f64 / (PUNTOS - 1) as f64);
            *p = Self::punto(f, fs);
        }
        Rejilla { fs, cookbook: false, puntos, hasta }
    }

    pub fn con(fs: f64, filtros: Filtros) -> Self {
        Rejilla { cookbook: filtros == Filtros::Cookbook, ..Self::new(fs) }
    }

    fn punto(f: f64, fs: f64) -> (f64, f64) {
        let w = 2.0 * PI * f;
        let t = (PI * f / fs).tan();
        (w * w, t * t)
    }
}

/// Una banda ya diseñada, en parámetros del SVF. La función de transferencia
/// es `H = m0 + (m1·s + m2)/(s² + k·s + 1)` con `s = j·tan(πf/fs)/g`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Diseno {
    pub g: f64,
    pub k: f64,
    pub m0: f64,
    pub m1: f64,
    pub m2: f64,
}

/// Centro y extremos a media anchura. Para Q baja se acota a media frecuencia.
fn puntos_banda(centro: f64, q: f64) -> [f64; 3] {
    let semiancho = 0.5 / q.max(1.0);
    [centro, centro * (1.0 - semiancho), centro * (1.0 + semiancho)]
}

impl Diseno {
    pub const IDENTIDAD: Diseno = Diseno { g: 1.0, k: 2.0, m0: 1.0, m1: 0.0, m2: 0.0 };

    pub fn calcular(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, rejilla: &Rejilla) -> Diseno {
        if ganancia_db == 0.0 {
            return Diseno::IDENTIDAD;
        }
        let fs = rejilla.fs;
        let frecuencia = frecuencia.clamp(1.0, BANDA_MAX_FS * fs);
        let q = q.clamp(Q_MIN, Q_MAX);
        if rejilla.cookbook {
            return Self::cookbook(tipo, frecuencia, ganancia_db, q, fs);
        }
        // Orientación con los polos en el lado de frecuencia baja / Q alto:
        // realce para campana y graves, corte para agudos. El resto, por
        // inversión.
        let magnitud = ganancia_db.abs();
        let (directa, invertir) = match tipo {
            Tipo::Campana | Tipo::Graves => (magnitud, ganancia_db < 0.0),
            Tipo::Agudos => (-magnitud, ganancia_db > 0.0),
        };
        let p = Prototipo::new(tipo, frecuencia, directa, q);
        let (g, k) = polos(&p, fs);

        // Ajuste de |N|² = m0²·x² + (c1² − 2·c0·m0)·x + c0², con x = tan²/g²,
        // al objetivo |H_a|²·|D|², en error relativo (≈ error en dB).
        let c0_2 = p.continua2();
        let g2 = g * g;
        let (mut aa, mut ab, mut bb, mut ac, mut bc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        let mut acumular = |(w2, t2): (f64, f64)| {
            let x = t2 / g2;
            let objetivo = p.magnitud2(w2) * ((1.0 - x) * (1.0 - x) + k * k * x);
            let a = x * x / objetivo;
            let b = x / objetivo;
            let c = c0_2 / objetivo - 1.0;
            aa += a * a;
            ab += a * b;
            bb += b * b;
            ac += a * c;
            bc += b * c;
        };
        for &pt in &rejilla.puntos {
            acumular(pt);
        }
        // Puntos extra alrededor de la frecuencia central. Un shelf con Q alto
        // tiene además dos resonancias estrechas, la de los polos y la de los
        // ceros, a f0·A^(±1/2): sin puntos en ellas la rejilla logarítmica no
        // las ve y el ajuste las aplana (más de 10 dB de error con Q 30).
        let mut agregar_punto = |f| {
            if f < rejilla.hasta {
                acumular(Rejilla::punto(f, fs));
            }
        };
        for f in puntos_banda(frecuencia, q) {
            agregar_punto(f);
        }
        if tipo != Tipo::Campana && q > 1.0 {
            for w in [p.wz, p.wp] {
                // Mantener el orden de suma de las resonancias: inferior, centro, superior.
                let [centro, inferior, superior] = puntos_banda(w / (2.0 * PI), q);
                for f in [inferior, centro, superior] {
                    agregar_punto(f);
                }
            }
        }
        let det = aa * bb - ab * ab;
        let (p2, p1) = if det > 0.0 && det.is_finite() {
            ((bc * ab - ac * bb) / det, (ac * ab - bc * aa) / det)
        } else {
            (c0_2, 0.0)
        };
        let c0 = c0_2.sqrt();
        let m0 = p2.max(PISO_RAIZ).sqrt();
        let c1 = (p1 + 2.0 * c0 * m0).max(PISO_RAIZ).sqrt();

        let (g, k, m0, c1, c0) = if invertir {
            // 1/H: los ceros pasan a ser los polos (fase mínima ⇒ estable).
            let r = (m0 * c0).sqrt();
            (g * (c0 / m0).sqrt(), c1 / r, 1.0 / m0, k / r, 1.0 / c0)
        } else {
            (g, k, m0, c1, c0)
        };
        Diseno { g, k, m0, m1: c1 - m0 * k, m2: c0 - m0 }
    }

    /// Biquad del *Audio EQ Cookbook* (RBJ) expresado como SVF: es la
    /// transformada bilineal del mismo prototipo con la frecuencia central
    /// pre-deformada (formulación de Simper). Idéntico al biquad, con la
    /// precisión del SVF.
    fn cookbook(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, fs: f64) -> Diseno {
        let a = 10f64.powf(ganancia_db / DB_A);
        let t = (PI * frecuencia / fs).tan();
        match tipo {
            Tipo::Campana => {
                let k = 1.0 / (q * a);
                Diseno { g: t, k, m0: 1.0, m1: k * (a * a - 1.0), m2: 0.0 }
            }
            Tipo::Graves => {
                let k = 1.0 / q;
                Diseno { g: t / a.sqrt(), k, m0: 1.0, m1: k * (a - 1.0), m2: a * a - 1.0 }
            }
            Tipo::Agudos => {
                let k = 1.0 / q;
                Diseno { g: t * a.sqrt(), k, m0: a * a, m1: k * a * (1.0 - a), m2: 1.0 - a * a }
            }
        }
    }

    /// |H|² del filtro digital en `f` Hz.
    pub fn magnitud2(&self, f: f64, fs: f64) -> f64 {
        let t = (PI * f / fs).tan() / self.g;
        let x = t * t;
        // H = (m0·s² + c1·s + c0)/(s² + k·s + 1), s = j·t
        let c1 = self.m1 + self.m0 * self.k;
        let c0 = self.m2 + self.m0;
        let n = (c0 - self.m0 * x) * (c0 - self.m0 * x) + c1 * c1 * x;
        let d = (1.0 - x) * (1.0 - x) + self.k * self.k * x;
        n / d
    }
}

/// Polos del prototipo llevados al plano z con `z = e^{sT}` y expresados como
/// `g`, `k` del SVF: `g² = (1+a1+a2)/(1−a1+a2)`, `k = 2(1−a2)/√((1+a1+a2)(1−a1+a2))`.
/// Las sumas se calculan sin cancelación (con `exp_m1`), para que el diseño
/// conserve la precisión a 20 Hz con 384 kHz o más.
fn polos(p: &Prototipo, fs: f64) -> (f64, f64) {
    let wt = p.wp / fs;
    let alfa = wt / (2.0 * p.qp);
    let disc = 1.0 - 1.0 / (4.0 * p.qp * p.qp);
    let (p0, p1) = if disc >= 0.0 {
        // Polos complejos e^{−alfa ± j·beta}.
        let beta = (disc.sqrt() * wt).min(BETA_MAX * PI);
        let e = (-alfa).exp();
        let u = (-alfa).exp_m1();
        let s = (beta / 2.0).sin();
        let c = (beta / 2.0).cos();
        (u * u + 4.0 * e * s * s, u * u + 4.0 * e * c * c)
    } else {
        // Polos reales e^{−alfa ± beta}.
        let beta = (-disc).sqrt() * wt;
        ((-alfa + beta).exp_m1() * (-alfa - beta).exp_m1(), (1.0 + (-alfa + beta).exp()) * (1.0 + (-alfa - beta).exp()))
    };
    let uno_menos_a2 = -(-2.0 * alfa).exp_m1();
    ((p0 / p1).sqrt(), 2.0 * uno_menos_a2 / (p0 * p1).sqrt())
}

/// Parámetros de una banda durante el suavizado: ganancia en dB, frecuencia
/// y Q en escala logarítmica.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Parametros {
    ganancia: f64,
    ln_f: f64,
    ln_q: f64,
}

struct EstadoBanda {
    id: u32,
    tipo: Tipo,
    actual: Parametros,
    /// Destino pedido por la configuración.
    tipo_destino: Tipo,
    destino: Parametros,
    /// La banda ya no está en la configuración: se lleva a 0 dB y se quita.
    quitar: bool,
    /// Tramos que faltan para llegar al destino intermedio.
    tramos: u32,
    diseno: Diseno,
    /// Estado del SVF por canal (ic1eq, ic2eq).
    estados: Vec<[f64; 2]>,
}

impl EstadoBanda {
    /// Destino inmediato: si hay que cambiar de tipo, primero a 0 dB.
    fn meta(&self) -> Parametros {
        if self.quitar || self.tipo != self.tipo_destino {
            Parametros { ganancia: 0.0, ..self.actual }
        } else {
            self.destino
        }
    }

    fn en_reposo(&self) -> bool {
        self.tramos == 0 && self.actual == self.meta() && self.tipo == self.tipo_destino
    }

    fn plana(&self) -> bool {
        self.actual.ganancia == 0.0 && (self.quitar || self.destino.ganancia == 0.0)
    }
}

/// Procesador del PEQ. Vive en el hilo del motor.
pub struct Peq {
    config: Config,
    fs: f64,
    canales: usize,
    rejilla: Rejilla,
    bandas: Vec<EstadoBanda>,
    preamp: f64,
    preamp_destino: f64,
    preamp_paso: f64,
    preamp_muestras: u32,
    /// Preamp automático medido para la pista que suena (pico real después
    /// del PEQ). `None`: se usa la cota conservadora de la configuración.
    preamp_auto_db: Option<f64>,
    /// Atenuación de la fuente (≤ 0 dB) para que una señal en coma flotante
    /// con picos por encima de 0 dBFS no recorte en la salida (§3.2). Se
    /// suma al preamp; el motor solo la usa con el PEQ apagado o plano.
    atenuacion_db: f64,
    tramos_transicion: u32,
    /// FIR de la curva gráfica que suena (None = sin curva).
    grafica: Option<Convolucion>,
    /// Durante un cambio de curva: la anterior, que se funde con la nueva.
    saliente: Option<Saliente>,
    /// Últimas muestras que llegaron al FIR (intercaladas, anillo), para
    /// arrancar una curva nueva con historia y que el fundido sea limpio.
    historia: Vec<f64>,
    pos_historia: usize,
    historia_llena: bool,
    /// Copia de trabajo del fundido y del precalentamiento.
    tampon_a: Vec<f64>,
    /// Comparación A/B con el volumen igualado.
    comparacion: Comparacion,
    /// Últimas muestras de entrada (sin procesar), para arrancar el perfil
    /// B de una comparación con historia y que entre sin transitorios.
    entrada: Anillo,
}

struct Saliente {
    conv: Option<Convolucion>,
    restantes: usize,
    total: usize,
}

impl Peq {
    pub fn new(config: Config) -> Self {
        let mut p = Peq {
            config: Config::default(),
            fs: 0.0,
            canales: 0,
            rejilla: Rejilla::new(FS_INICIAL as f64),
            bandas: Vec::new(),
            preamp: 1.0,
            preamp_destino: 1.0,
            preamp_paso: 0.0,
            preamp_muestras: 0,
            preamp_auto_db: None,
            atenuacion_db: 0.0,
            tramos_transicion: 1,
            grafica: None,
            saliente: None,
            historia: Vec::new(),
            pos_historia: 0,
            historia_llena: false,
            tampon_a: Vec::new(),
            comparacion: Comparacion::new(),
            entrada: Anillo::default(),
        };
        p.config = config.saneada();
        p.formato(FS_INICIAL, CANALES_INICIALES);
        p
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Ajusta el procesador al formato de la pista. Si cambia, los filtros se
    /// rediseñan para la frecuencia nueva y se parte de estado cero.
    pub fn formato(&mut self, frecuencia: u32, canales: u16) {
        let fs = frecuencia.max(1) as f64;
        let canales = canales.max(1) as usize;
        if fs == self.fs && canales == self.canales {
            return;
        }
        self.fs = fs;
        self.canales = canales;
        self.rejilla = Rejilla::con(fs, self.config.filtros);
        self.tramos_transicion = ((SUAVIZADO_S * fs) / TRAMO as f64).ceil().max(1.0) as u32;
        self.historia = vec![0.0; grafica::longitud(fs) * canales];
        self.pos_historia = 0;
        self.historia_llena = false;
        self.entrada = Anillo::new(grafica::longitud(fs).max((CALENTAR_B_S * fs) as usize) * canales);
        if let Some(o) = &mut self.comparacion.otro {
            o.formato(frecuencia, canales as u16);
        }
        // La curva se rediseña para la frecuencia nueva.
        self.grafica = None;
        self.saliente = None;
        let config = self.config.clone();
        self.configurar(config, false);
    }

    /// Aplica una configuración. Con `suave` los parámetros se mueven en
    /// ~15 ms sin clics; sin él el cambio es inmediato (no está sonando).
    pub fn configurar(&mut self, config: Config, suave: bool) {
        let config = config.saneada();
        // Cambiar el diseño de los filtros rediseña todas las bandas (las
        // que siguen en la configuración hacen su rampa con el diseño nuevo).
        if config.filtros != self.config.filtros {
            self.rejilla = Rejilla::con(self.fs.max(1.0), config.filtros);
        }
        for b in &mut self.bandas {
            b.quitar = true;
        }
        for c in &config.bandas {
            let destino = Parametros {
                ganancia: config.ganancia_efectiva(c),
                ln_f: c.frecuencia.min(BANDA_MAX_FS * self.fs).ln(),
                ln_q: c.q.ln(),
            };
            match self.bandas.iter_mut().find(|b| b.id == c.id) {
                Some(b) => {
                    b.quitar = false;
                    b.tipo_destino = c.tipo;
                    b.destino = destino;
                    b.tramos = self.tramos_transicion;
                }
                None => self.bandas.push(EstadoBanda {
                    id: c.id,
                    tipo: c.tipo,
                    actual: Parametros { ganancia: 0.0, ..destino },
                    tipo_destino: c.tipo,
                    destino,
                    quitar: false,
                    tramos: self.tramos_transicion,
                    diseno: Diseno::IDENTIDAD,
                    estados: vec![[0.0; 2]; self.canales],
                }),
            }
        }
        for b in &mut self.bandas {
            if b.quitar {
                b.tramos = self.tramos_transicion;
            }
        }
        let fir = config.fir(self.fs);
        self.config = config;
        self.cambiar_grafica(fir, suave);
        self.rampa_preamp(suave);

        if !suave {
            self.bandas.retain(|b| !b.quitar);
            for b in &mut self.bandas {
                b.tipo = b.tipo_destino;
                b.actual = b.destino;
                b.tramos = 0;
                b.diseno = Diseno::calcular(b.tipo, b.actual.ln_f.exp(), b.actual.ganancia, b.actual.ln_q.exp(), &self.rejilla);
                b.estados = vec![[0.0; 2]; self.canales];
            }
        }
    }

    /// Lleva el preamp a lo que pide la configuración (con el automático
    /// medido, si lo hay), en ~15 ms con `suave`.
    fn rampa_preamp(&mut self, suave: bool) {
        self.preamp_destino = 10f64.powf((self.config.preamp_con(self.fs, self.preamp_auto_db) + self.atenuacion_db) / DB_AMPLITUD);
        if suave && self.preamp_destino != self.preamp {
            let muestras = self.tramos_transicion * TRAMO as u32;
            self.preamp_muestras = muestras;
            self.preamp_paso = (self.preamp_destino - self.preamp) / muestras as f64;
        } else {
            self.preamp = self.preamp_destino;
            self.preamp_muestras = 0;
        }
    }

    /// Fija el preamp automático medido para lo que suena (`None` = cota
    /// conservadora). Solo cuenta con «Auto» activado.
    pub fn fijar_preamp_auto(&mut self, db: Option<f64>, suave: bool) {
        if self.preamp_auto_db == db {
            return;
        }
        self.preamp_auto_db = db;
        self.rampa_preamp(suave);
    }

    pub fn preamp_auto(&self) -> Option<f64> {
        self.preamp_auto_db
    }

    /// Fija la atenuación de la fuente (≤ 0 dB; 0 = ninguna). Con `suave`
    /// entra con la misma rampa que el preamp.
    pub fn fijar_atenuacion(&mut self, db: f64, suave: bool) {
        let db = if db.is_finite() { db.clamp(-GANANCIA_MAX, 0.0) + 0.0 } else { 0.0 };
        if self.atenuacion_db == db {
            return;
        }
        self.atenuacion_db = db;
        self.rampa_preamp(suave);
    }

    pub fn atenuacion(&self) -> f64 {
        self.atenuacion_db
    }

    /// Preamp que se está aplicando (destino de la rampa), en dB.
    pub fn preamp_db(&self) -> f64 {
        DB_AMPLITUD * self.preamp_destino.log10() + 0.0
    }

    /// Frecuencia de muestreo a la que trabaja.
    pub fn frecuencia(&self) -> f64 {
        self.fs
    }

    /// Pone, quita o cambia el FIR de la curva gráfica.
    fn cambiar_grafica(&mut self, fir: Option<Arc<Fir>>, suave: bool) {
        let igual = match (&self.grafica, &fir) {
            (Some(c), Some(f)) => Arc::ptr_eq(&c.fir, f),
            (None, None) => true,
            _ => false,
        };
        if igual {
            return;
        }
        let nueva = fir.map(|f| {
            let mut c = Convolucion::new(f, self.canales);
            if suave {
                self.precalentar(&mut c);
            }
            c
        });
        let anterior = std::mem::replace(&mut self.grafica, nueva);
        if suave {
            let total = ((FUNDIDO_GRAFICA_S * self.fs) as usize).max(1);
            // Si ya había un fundido en curso se sigue desde la curva que
            // sonaba más fuerte.
            let conv = match self.saliente.take() {
                Some(s) if s.restantes * 2 > s.total => s.conv,
                _ => anterior,
            };
            self.saliente = Some(Saliente { conv, restantes: total, total });
        } else {
            self.saliente = None;
        }
    }

    /// Pasa la historia reciente por un FIR nuevo para que empiece con el
    /// mismo estado que tendría si hubiera estado sonando.
    fn precalentar(&mut self, c: &mut Convolucion) {
        if self.historia.is_empty() {
            return;
        }
        let mut t = std::mem::take(&mut self.tampon_a);
        t.clear();
        if self.historia_llena {
            t.extend_from_slice(&self.historia[self.pos_historia..]);
        }
        t.extend_from_slice(&self.historia[..self.pos_historia]);
        c.procesar(&mut t);
        self.tampon_a = t;
    }

    fn recordar(&mut self, muestras: &[f64]) {
        let n = self.historia.len();
        if n == 0 {
            return;
        }
        let mut resto = if muestras.len() > n { &muestras[muestras.len() - n..] } else { muestras };
        if muestras.len() >= n {
            self.historia_llena = true;
        }
        while !resto.is_empty() {
            let k = resto.len().min(n - self.pos_historia);
            self.historia[self.pos_historia..self.pos_historia + k].copy_from_slice(&resto[..k]);
            resto = &resto[k..];
            self.pos_historia += k;
            if self.pos_historia == n {
                self.pos_historia = 0;
                self.historia_llena = true;
            }
        }
    }

    /// Olvida la historia de los filtros (búsqueda o salto de pista).
    pub fn reiniciar(&mut self) {
        for b in &mut self.bandas {
            for e in &mut b.estados {
                *e = [0.0; 2];
            }
        }
        if let Some(c) = &mut self.grafica {
            c.reiniciar();
        }
        // Tras un salto no hay nada que fundir: suena ya la curva nueva (y
        // el lado de la comparación que se eligió).
        self.saliente = None;
        let c = &mut self.comparacion;
        for r in [&mut c.mezcla, &mut c.a, &mut c.b] {
            r.saltar();
        }
        if let Some(o) = &mut c.otro {
            o.reiniciar();
        }
        self.entrada.vaciar();
        self.pos_historia = 0;
        self.historia_llena = false;
        self.historia.fill(0.0);
    }

    /// ¿El procesador no modifica la señal ahora mismo ni tiene transiciones
    /// pendientes? Si es así el motor no lo ejecuta (bypass bit-perfect).
    pub fn plano(&self) -> bool {
        self.preamp == 1.0
            && self.preamp_destino == 1.0
            && self.bandas.iter().all(|b| b.plana())
            && self.grafica.is_none()
            && self.saliente.is_none()
            && !self.comparacion.en_uso()
    }

    /// Empieza, cambia o termina (`None`) la comparación A/B. Con `suave`,
    /// el cambio de lado es un fundido de 40 ms y las ganancias van en rampa
    /// de 50 ms; sin él, inmediato (no está sonando).
    pub fn comparar(&mut self, igualacion: Option<Igualacion>, suave: bool) {
        let muestras = |s: f64| if suave { ((s * self.fs) as u32).max(1) } else { 0 };
        let (fundido, rampa) = (muestras(FUNDIDO_AB_S), muestras(RAMPA_IGUALACION_S));
        let c = &mut self.comparacion;
        let lineal = |db: f64| if db.is_finite() { 10f64.powf(db.clamp(-GANANCIA_MAX, GANANCIA_MAX) / DB_AMPLITUD) } else { 1.0 };
        match igualacion {
            Some(i) => {
                let (a, b) = (lineal(i.a_db), lineal(i.b_db));
                // Un lado que no se oye toma su ganancia al momento: así entra
                // ya igualado, sin rampa audible.
                let (oye_a, oye_b) = (c.oye_a(), c.oye_b());
                c.a.ir(a, if oye_a { rampa } else { 0 });
                c.b.ir(b, if oye_b { rampa } else { 0 });
                c.mezcla.ir(if i.lado == Lado::B { 1.0 } else { 0.0 }, fundido);
                c.activa = true;
            }
            None => {
                c.activa = false;
                c.mezcla.ir(0.0, fundido);
                c.a.ir(1.0, rampa);
            }
        }
    }

    /// Lado que suena (o hacia el que se funde), si hay comparación.
    pub fn lado(&self) -> Option<Lado> {
        let c = &self.comparacion;
        c.activa.then_some(if c.mezcla.destino > 0.5 { Lado::B } else { Lado::A })
    }

    /// Fija el perfil del lado B (`None`: la fuente sin EQ) y su preamp
    /// automático medido (como `fijar_preamp_auto`). Un perfil nuevo arranca
    /// con la historia reciente de la entrada: si B no se oye, con el estado
    /// exacto de haber estado sonando; si se oye (cambia la fuente sin EQ por
    /// un perfil), entra como cuando se edita el PEQ en marcha (bandas y
    /// preamp en rampa, curva con fundido), sin clics. Quitarlo mientras
    /// suena lo lleva a plano con la misma rampa.
    pub fn fijar_b(&mut self, config: Option<Config>, auto_db: Option<f64>, suave: bool) {
        let oye_b = suave && self.comparacion.oye_b();
        let config = config.map(Config::saneada);
        if let Some(o) = &mut self.comparacion.otro {
            match config {
                Some(c) => {
                    if *o.config() != c {
                        o.configurar(c, suave);
                    }
                    o.fijar_preamp_auto(auto_db, suave);
                }
                None if oye_b => {
                    if o.config().activado {
                        let plano = Config { activado: false, ..o.config().clone() };
                        o.configurar(plano, true);
                    }
                }
                None => self.comparacion.otro = None,
            }
            return;
        }
        let Some(c) = config else { return };
        let mut t = std::mem::take(&mut self.tampon_a);
        self.entrada.copiar_en(&mut t);
        let o = if oye_b {
            let mut o = Peq::new(Config { activado: false, filtros: c.filtros, ..Config::default() });
            o.formato(self.fs as u32, self.canales as u16);
            o.entrada.guardar(&t);
            o.recordar(&t);
            o.preamp_auto_db = auto_db;
            o.configurar(c, true);
            o
        } else {
            let mut o = Peq::new(c);
            o.formato(self.fs as u32, self.canales as u16);
            o.fijar_preamp_auto(auto_db, false);
            o.procesar(&mut t);
            o
        };
        self.tampon_a = t;
        self.comparacion.otro = Some(Box::new(o));
    }

    /// Configuración del perfil B, si lo hay.
    pub fn config_b(&self) -> Option<&Config> {
        self.comparacion.otro.as_ref().map(|o| o.config())
    }

    /// Preamp que aplica el perfil B (dB), si lo hay.
    pub fn preamp_db_b(&self) -> Option<f64> {
        self.comparacion.otro.as_ref().map(|o| o.preamp_db())
    }

    /// Intercambia los perfiles A y B sin que cambie lo que suena: el
    /// procesador de B pasa a ser el del PEQ (con todo su estado) y el del
    /// PEQ pasa a B; la mezcla y las ganancias se dan la vuelta. Devuelve
    /// `false` si no hay perfil B (B es la fuente sin EQ).
    pub fn intercambiar(&mut self) -> bool {
        let Some(mut otro) = self.comparacion.otro.take() else {
            return false;
        };
        let mut c = std::mem::replace(&mut self.comparacion, Comparacion::new());
        std::mem::swap(self, &mut *otro);
        c.mezcla = c.mezcla.espejo();
        std::mem::swap(&mut c.a, &mut c.b);
        c.otro = Some(otro);
        self.comparacion = c;
        true
    }

    /// Mezcla la salida del PEQ (A) con la del perfil B o, sin perfil, con
    /// la entrada guardada.
    fn mezclar(&mut self, muestras: &mut [f64]) {
        let canales = self.canales;
        let c = &mut self.comparacion;
        if let Some(o) = &mut c.otro {
            o.procesar(&mut c.tampon);
        }
        for (frame, b) in muestras.chunks_mut(canales).zip(c.tampon.chunks(canales)) {
            let m = c.mezcla.avanzar();
            let (ga, gb) = (c.a.avanzar(), c.b.avanzar());
            // Fundido de coseno de ganancia constante: las dos señales están
            // muy correladas (es la misma música).
            let wb = if m <= 0.0 { 0.0 } else if m >= 1.0 { 1.0 } else { 0.5 - 0.5 * (PI * m).cos() };
            let (ka, kb) = (ga * (1.0 - wb), gb * wb);
            for (y, x) in frame.iter_mut().zip(b) {
                *y = *y * ka + *x * kb;
            }
        }
        if !c.activa && c.mezcla.quieta() && c.a.quieta() {
            c.tampon = Vec::new();
            c.otro = None;
        }
    }

    /// Procesa `muestras` intercaladas en el sitio.
    pub fn procesar(&mut self, muestras: &mut [f64]) {
        let canales = self.canales;
        debug_assert_eq!(muestras.len() % canales, 0);
        let comparar = self.comparacion.en_uso();
        self.entrada.guardar(muestras);
        if comparar {
            self.comparacion.tampon.clear();
            self.comparacion.tampon.extend_from_slice(muestras);
        }
        self.aplicar_preamp(muestras);
        for trozo in muestras.chunks_mut(TRAMO * canales) {
            let frames = trozo.len() / canales;
            for b in &mut self.bandas {
                if b.en_reposo() {
                    if b.actual.ganancia != 0.0 {
                        tramo_fijo(b, trozo, canales);
                    }
                    continue;
                }
                // Avanza los parámetros un tramo y rediseña.
                let anterior = b.diseno;
                avanzar(b, self.tramos_transicion);
                b.diseno = Diseno::calcular(b.tipo, b.actual.ln_f.exp(), b.actual.ganancia, b.actual.ln_q.exp(), &self.rejilla);
                tramo_interpolado(b, anterior, trozo, canales, frames);
            }
        }
        // Las bandas quitadas que ya llegaron a 0 dB desaparecen.
        self.bandas.retain(|b| !(b.quitar && b.actual.ganancia == 0.0));
        self.aplicar_grafica(muestras);
        if comparar {
            self.mezclar(muestras);
        }
        if self.plano() {
            self.reiniciar();
        }
    }

    fn aplicar_grafica(&mut self, muestras: &mut [f64]) {
        // La historia se guarda siempre, por si llega una curva nueva.
        self.recordar(muestras);
        let Some(s) = &mut self.saliente else {
            if let Some(c) = &mut self.grafica {
                c.procesar(muestras);
            }
            return;
        };
        let mut viejo = std::mem::take(&mut self.tampon_a);
        viejo.clear();
        viejo.extend_from_slice(muestras);
        if let Some(c) = &mut s.conv {
            c.procesar(&mut viejo);
        }
        if let Some(c) = &mut self.grafica {
            c.procesar(muestras);
        }
        let canales = self.canales;
        let total = s.total as f64;
        for (frame, v) in muestras.chunks_mut(canales).zip(viejo.chunks(canales)) {
            if s.restantes == 0 {
                break;
            }
            s.restantes -= 1;
            // Ganancia lineal: las dos señales están muy correladas.
            let t = 1.0 - s.restantes as f64 / total;
            for (m, v) in frame.iter_mut().zip(v) {
                *m = v + (*m - v) * t;
            }
        }
        if s.restantes == 0 {
            self.saliente = None;
        }
        self.tampon_a = viejo;
    }

    fn aplicar_preamp(&mut self, muestras: &mut [f64]) {
        if self.preamp_muestras == 0 {
            if self.preamp != 1.0 {
                for m in muestras.iter_mut() {
                    *m *= self.preamp;
                }
            }
            return;
        }
        for frame in muestras.chunks_mut(self.canales) {
            if self.preamp_muestras > 0 {
                self.preamp_muestras -= 1;
                self.preamp = if self.preamp_muestras == 0 { self.preamp_destino } else { self.preamp + self.preamp_paso };
            }
            for m in frame {
                *m *= self.preamp;
            }
        }
    }
}

/// Mueve los parámetros de la banda un tramo hacia su destino inmediato.
fn avanzar(b: &mut EstadoBanda, tramos_transicion: u32) {
    // En 0 dB la banda es la identidad: el tipo, la frecuencia y el Q pueden
    // saltar sin que se oiga.
    if b.actual.ganancia == 0.0 {
        if b.tipo != b.tipo_destino {
            b.tipo = b.tipo_destino;
            b.tramos = tramos_transicion;
        }
        if !b.quitar {
            b.actual.ln_f = b.destino.ln_f;
            b.actual.ln_q = b.destino.ln_q;
        }
    }
    let meta = b.meta();
    let n = b.tramos.max(1) as f64;
    if b.tramos <= 1 {
        b.actual = meta;
        // Tras llegar a 0 dB para cambiar de tipo queda otra rampa por hacer.
        b.tramos = if b.tipo != b.tipo_destino { tramos_transicion } else { 0 };
    } else {
        b.actual.ganancia += (meta.ganancia - b.actual.ganancia) / n;
        b.actual.ln_f += (meta.ln_f - b.actual.ln_f) / n;
        b.actual.ln_q += (meta.ln_q - b.actual.ln_q) / n;
        b.tramos -= 1;
    }
}

/// SVF trapezoidal de Simper. El tramo fijo calcula los coeficientes una
/// vez por bloque y el interpolado los renueva para cada muestra.
struct CoeficientesSvf {
    a1: f64,
    a2: f64,
    a3: f64,
    mezcla: [f64; 3],
}

impl CoeficientesSvf {
    #[inline]
    fn de(d: Diseno) -> Self {
        let a1 = 1.0 / (1.0 + d.g * (d.g + d.k));
        let a2 = d.g * a1;
        Self { a1, a2, a3: d.g * a2, mezcla: [d.m0, d.m1, d.m2] }
    }

    #[inline]
    fn filtrar(&self, v0: f64, estado: &mut [f64; 2]) -> f64 {
        let [ic1, ic2] = *estado;
        let v3 = v0 - ic2;
        let v1 = self.a1 * ic1 + self.a2 * v3;
        let v2 = ic2 + self.a2 * ic1 + self.a3 * v3;
        *estado = [2.0 * v1 - ic1, 2.0 * v2 - ic2];
        let [m0, m1, m2] = self.mezcla;
        m0 * v0 + m1 * v1 + m2 * v2
    }
}

fn tramo_fijo(b: &mut EstadoBanda, trozo: &mut [f64], canales: usize) {
    let filtro = CoeficientesSvf::de(b.diseno);
    for (c, estado) in b.estados.iter_mut().enumerate() {
        let mut memoria = *estado;
        for m in trozo[c..].iter_mut().step_by(canales) {
            *m = filtro.filtrar(*m, &mut memoria);
        }
        *estado = memoria;
    }
}

/// Cada muestra usa un SVF válido (g, k > 0), así que la transición es estable.
fn tramo_interpolado(b: &mut EstadoBanda, desde: Diseno, trozo: &mut [f64], canales: usize, frames: usize) {
    let hasta = b.diseno;
    let n = frames as f64;
    for (c, estado) in b.estados.iter_mut().enumerate() {
        let mut memoria = *estado;
        for (i, m) in trozo[c..].iter_mut().step_by(canales).enumerate() {
            let t = (i + 1) as f64 / n;
            let interpolar = |a: f64, b: f64| a + (b - a) * t;
            let filtro = CoeficientesSvf::de(Diseno {
                g: interpolar(desde.g, hasta.g),
                k: interpolar(desde.k, hasta.k),
                m0: interpolar(desde.m0, hasta.m0),
                m1: interpolar(desde.m1, hasta.m1),
                m2: interpolar(desde.m2, hasta.m2),
            });
            *m = filtro.filtrar(*m, &mut memoria);
        }
        *estado = memoria;
    }
}

/// Biquad del *Audio EQ Cookbook* (transformada bilineal), solo como
/// referencia para las pruebas y la comparación de §5.4.
pub fn magnitud2_cookbook(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, fs: f64, f: f64) -> f64 {
    let a = 10f64.powf(ganancia_db / DB_A);
    let w0 = 2.0 * PI * frecuencia / fs;
    let (s, c) = w0.sin_cos();
    let alfa = s / (2.0 * q);
    let r = 2.0 * a.sqrt() * alfa;
    let (b, d) = match tipo {
        Tipo::Campana => ([1.0 + alfa * a, -2.0 * c, 1.0 - alfa * a], [1.0 + alfa / a, -2.0 * c, 1.0 - alfa / a]),
        Tipo::Graves => (
            [a * ((a + 1.0) - (a - 1.0) * c + r), 2.0 * a * ((a - 1.0) - (a + 1.0) * c), a * ((a + 1.0) - (a - 1.0) * c - r)],
            [(a + 1.0) + (a - 1.0) * c + r, -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - r],
        ),
        Tipo::Agudos => (
            [a * ((a + 1.0) + (a - 1.0) * c + r), -2.0 * a * ((a - 1.0) + (a + 1.0) * c), a * ((a + 1.0) + (a - 1.0) * c - r)],
            [(a + 1.0) - (a - 1.0) * c + r, 2.0 * ((a - 1.0) - (a + 1.0) * c), (a + 1.0) - (a - 1.0) * c - r],
        ),
    };
    let w = 2.0 * PI * f / fs;
    let m2 = |k: [f64; 3]| {
        let re = k[0] + k[1] * w.cos() + k[2] * (2.0 * w).cos();
        let im = k[1] * w.sin() + k[2] * (2.0 * w).sin();
        re * re + im * im
    };
    m2(b) / m2(d)
}

/// Mayor desviación (dB) de una banda frente a su curva analógica hasta
/// 20 kHz a `fs`, y dónde ocurre (Hz).
pub fn desviacion_maxima(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, fs: f64) -> (f64, f64) {
    let d = Diseno::calcular(tipo, frecuencia, ganancia_db, q, &Rejilla::new(fs));
    let hasta = AUDIBLE_HASTA_HZ.min(CASI_NYQUIST * fs);
    let mut peor = (0.0, 0.0);
    for i in 0..=DESVIACION_PASOS {
        let f = FRECUENCIA_MIN * (hasta / FRECUENCIA_MIN).powf(i as f64 / DESVIACION_PASOS as f64);
        let e = (DB_POTENCIA * (d.magnitud2(f, fs) / magnitud2_analogica(tipo, frecuencia, ganancia_db, q, f)).log10()).abs();
        if e > peor.0 {
            peor = (e, f);
        }
    }
    peor
}

/// |H|² del prototipo analógico (la curva objetivo).
pub fn magnitud2_analogica(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, f: f64) -> f64 {
    let w = 2.0 * PI * f;
    Prototipo::new(tipo, frecuencia, ganancia_db, q).magnitud2(w * w)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const TIPOS: [Tipo; 3] = [Tipo::Campana, Tipo::Graves, Tipo::Agudos];

    fn db(m2: f64) -> f64 {
        10.0 * m2.log10()
    }

    fn banda(id: u32, tipo: Tipo, f: f64, g: f64, q: f64) -> Banda {
        Banda { id, tipo, frecuencia: f, ganancia_db: g, q, activa: true }
    }

    fn config(bandas: Vec<Banda>) -> Config {
        Config { activado: true, preamp_db: 0.0, preamp_auto: false, bandas, grafica: None, medida: None, filtros: Default::default() }
    }

    /// Mayor error frente al prototipo analógico hasta 20 kHz.
    fn error_maximo(fs: f64, f_max: f64, g_max: f64, cookbook: bool) -> f64 {
        let rejilla = Rejilla::new(fs);
        let hasta = AUDIBLE_HASTA_HZ.min(CASI_NYQUIST * fs);
        let mut peor: f64 = 0.0;
        for tipo in TIPOS {
            for f0 in [20.0, 50.0, 100.0, 500.0, 1000.0, 3000.0, 6000.0, 10_000.0, 14_000.0, 16_000.0, 20_000.0] {
                for g in [-24.0, -12.0, -6.0, -3.0, 3.0, 6.0, 12.0, 24.0f64] {
                    for q in [0.3, 0.5, 0.707, 1.0, 1.41, 2.0, 4.0, 8.0] {
                        if f0 > f_max || g.abs() > g_max || (tipo != Tipo::Campana && q > 1.5) {
                            continue;
                        }
                        let d = Diseno::calcular(tipo, f0, g, q, &rejilla);
                        for i in 0..=400 {
                            let f = 10.0 * (hasta / 10.0f64).powf(i as f64 / 400.0);
                            let real = if cookbook { magnitud2_cookbook(tipo, f0, g, q, fs, f) } else { d.magnitud2(f, fs) };
                            peor = peor.max((db(real) - db(magnitud2_analogica(tipo, f0, g, q, f))).abs());
                        }
                    }
                }
            }
        }
        peor
    }

    #[test]
    fn coincide_con_el_prototipo_analogico() {
        // A 88.2 kHz o más, cualquier ajuste queda dentro de 0.05 dB.
        for fs in [88_200.0, 96_000.0, 176_400.0, 192_000.0, 384_000.0] {
            let e = error_maximo(fs, 20_000.0, 24.0, false);
            assert!(e < 0.05, "{fs} Hz: {e} dB");
        }
        // A 44.1/48 kHz un filtro de segundo orden no puede seguir del todo al
        // analógico pegado a Nyquist, pero queda muy por debajo del Cookbook.
        for (fs, f_max, limite) in [(44_100.0, 6000.0, 0.6), (48_000.0, 6000.0, 0.5), (44_100.0, 20_000.0, 1.6), (48_000.0, 20_000.0, 0.8)] {
            let e = error_maximo(fs, f_max, 24.0, false);
            let c = error_maximo(fs, f_max, 24.0, true);
            assert!(e < limite, "{fs} Hz hasta {f_max}: {e} dB");
            assert!(e < c / 4.0, "{fs} Hz hasta {f_max}: matched {e} dB, cookbook {c} dB");
        }
    }

    #[test]
    fn realce_y_corte_son_inversos_exactos() {
        let fs = 44_100.0;
        let c = config(vec![banda(1, Tipo::Campana, 9000.0, 7.5, 1.3), banda(2, Tipo::Campana, 9000.0, -7.5, 1.3),
            banda(3, Tipo::Agudos, 5000.0, 9.0, 0.8), banda(4, Tipo::Agudos, 5000.0, -9.0, 0.8),
            banda(5, Tipo::Graves, 120.0, -4.0, 0.6), banda(6, Tipo::Graves, 120.0, 4.0, 0.6)]);
        let f: Vec<f64> = (1..200).map(|i| i as f64 * 110.0).collect();
        for v in c.respuesta_db(fs, &f) {
            assert!(v.abs() < 1e-9, "{v}");
        }
    }

    /// La respuesta medida del procesador (con el SVF real) coincide con la
    /// de diseño: valida la conversión a g, k, m0, m1, m2 y el filtro.
    #[test]
    fn el_filtro_real_tiene_la_respuesta_de_diseno() {
        for fs in [44_100u32, 192_000] {
            let c = config(vec![banda(1, Tipo::Campana, 3000.0, 9.0, 2.0), banda(2, Tipo::Graves, 80.0, 6.0, 0.7),
                banda(3, Tipo::Agudos, 9000.0, -8.0, 0.7), banda(4, Tipo::Campana, 30.0, -5.0, 4.0)]);
            let mut p = Peq::new(c.clone());
            p.formato(fs, 1);
            // Respuesta al impulso y DFT en unas pocas frecuencias.
            let n = fs as usize * 2;
            let mut h = vec![0.0; n];
            h[0] = 1.0;
            p.procesar(&mut h);
            for f in [20.0, 31.0, 80.0, 250.0, 1000.0, 3000.0, 7000.0, 12_000.0, 19_000.0] {
                let w = 2.0 * PI * f / fs as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in h.iter().enumerate() {
                    re += v * (w * i as f64).cos();
                    im -= v * (w * i as f64).sin();
                }
                let medido = db(re * re + im * im);
                let esperado = c.respuesta_db(fs as f64, &[f])[0];
                assert!((medido - esperado).abs() < 1e-6, "{fs} Hz, {f} Hz: {medido} vs {esperado}");
            }
        }
    }

    #[test]
    fn modo_cookbook_es_el_biquad_de_poweramp() {
        // El diseño «como Poweramp» coincide con el biquad del Cookbook en
        // todas las frecuencias, y el filtro real suena así.
        for fs in [44_100.0, 48_000.0, 96_000.0] {
            let rejilla = Rejilla::con(fs, Filtros::Cookbook);
            for tipo in [Tipo::Campana, Tipo::Graves, Tipo::Agudos] {
                for (f0, g, q) in [(16_000.0, 6.0, 1.4), (10_000.0, -9.0, 0.7), (60.0, 8.0, 0.5), (3000.0, 4.0, 4.0), (19_000.0, 12.0, 0.3)] {
                    let d = Diseno::calcular(tipo, f0, g, q, &rejilla);
                    for i in 0..=200 {
                        let f = 10.0 * (0.49 * fs / 10.0f64).powf(i as f64 / 200.0);
                        let e = db(d.magnitud2(f, fs)) - db(magnitud2_cookbook(tipo, f0, g, q, fs, f));
                        assert!(e.abs() < 1e-6, "{tipo:?} {f0} Hz {g} dB Q{q} a {fs}: {e} dB en {f} Hz");
                    }
                }
            }
        }
        let mut c = config(vec![banda(1, Tipo::Agudos, 9000.0, 6.0, 0.7), banda(2, Tipo::Campana, 16_000.0, 5.0, 2.0)]);
        c.filtros = Filtros::Cookbook;
        let mut p = Peq::new(c.clone());
        p.formato(44_100, 1);
        let mut h = vec![0.0; 44_100];
        h[0] = 1.0;
        p.procesar(&mut h);
        for f in [1000.0, 9000.0, 16_000.0, 20_000.0] {
            let w = 2.0 * PI * f / 44_100.0;
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in h.iter().enumerate() {
                re += v * (w * i as f64).cos();
                im -= v * (w * i as f64).sin();
            }
            let esperado: f64 = c.bandas.iter().map(|b| db(magnitud2_cookbook(b.tipo, b.frecuencia, b.ganancia_db, b.q, 44_100.0, f))).sum();
            assert!((db(re * re + im * im) - esperado).abs() < 1e-6, "{f} Hz");
        }
        // Y suena distinto de la curva analógica en agudos (el motivo de
        // la opción): a 20 kHz, varios dB.
        let mut a = c.clone();
        a.filtros = Filtros::Analogicos;
        let dif = c.respuesta_db(44_100.0, &[20_000.0])[0] - a.respuesta_db(44_100.0, &[20_000.0])[0];
        assert!(dif.abs() > 2.0, "{dif}");
    }

    #[test]
    fn cambiar_de_diseno_en_marcha_sin_clics() {
        let fs = 44_100.0;
        let bandas = vec![banda(1, Tipo::Agudos, 12_000.0, 9.0, 1.0), banda(2, Tipo::Campana, 15_000.0, 8.0, 3.0), banda(3, Tipo::Graves, 80.0, 6.0, 0.7)];
        let mut p = Peq::new(config(bandas.clone()));
        p.formato(44_100, 1);
        let mut fase: f64 = 0.0;
        let mut ultimo = 0.0;
        let mut salto_max: f64 = 0.0;
        for vuelta in 0..40 {
            let mut c = config(bandas.clone());
            c.filtros = if vuelta % 2 == 0 { Filtros::Cookbook } else { Filtros::Analogicos };
            p.configurar(c, true);
            let mut x: Vec<f64> = (0..441)
                .map(|_| {
                    fase += 2.0 * PI * 440.0 / fs;
                    0.1 * fase.sin()
                })
                .collect();
            p.procesar(&mut x);
            for v in x {
                assert!(v.is_finite());
                salto_max = salto_max.max((v - ultimo).abs());
                ultimo = v;
            }
        }
        // 440 Hz a 0.1 con +6 dB en graves: entre muestras salta ~0.013.
        assert!(salto_max < 0.03, "salto de {salto_max}");
        // Al final suena el diseño pedido.
        let c = p.config().clone();
        assert_eq!(c.filtros, Filtros::Analogicos);
        p.reiniciar();
        let mut h = vec![0.0; 44_100];
        h[0] = 1.0;
        p.procesar(&mut h);
        let w = 2.0 * PI * 18_000.0 / fs;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in h.iter().enumerate() {
            re += v * (w * i as f64).cos();
            im -= v * (w * i as f64).sin();
        }
        assert!((db(re * re + im * im) - c.respuesta_db(fs, &[18_000.0])[0]).abs() < 1e-6);
    }

    #[test]
    fn plano_no_toca_la_senal() {
        let c = config(vec![banda(1, Tipo::Campana, 1000.0, 0.0, 1.0), Banda { activa: false, ..banda(2, Tipo::Graves, 100.0, 6.0, 0.7) }]);
        assert!(c.plana());
        let mut p = Peq::new(c);
        assert!(p.plano());
        let original: Vec<f64> = (0..4096).map(|i| ((i * 7919) % 2001) as f64 / 1000.0 - 1.0).collect();
        let mut x = original.clone();
        p.procesar(&mut x);
        assert_eq!(x, original);
        // Desactivado del todo también es plano, aunque tenga bandas.
        let mut d = config(vec![banda(1, Tipo::Campana, 1000.0, 6.0, 1.0)]);
        d.activado = false;
        assert!(d.plana() && Peq::new(d).plano());
    }

    #[test]
    fn vuelve_a_plano_tras_la_transicion() {
        let activa = config(vec![banda(1, Tipo::Campana, 1000.0, 12.0, 1.0)]);
        let mut p = Peq::new(activa.clone());
        assert!(!p.plano());
        let mut apagada = activa;
        apagada.activado = false;
        p.configurar(apagada, true);
        assert!(!p.plano(), "la rampa a 0 dB todavía no terminó");
        let mut x = vec![0.25; 44_100 * 2 / 10];
        p.procesar(&mut x);
        assert!(p.plano());
        // Al final de la rampa la salida ya es exactamente la entrada.
        assert_eq!(x[x.len() - 2..], [0.25, 0.25]);
    }

    /// Cambios bruscos y repetidos de todos los parámetros: sin NaN, sin
    /// inestabilidad y sin saltos (clics) en una senoidal.
    #[test]
    fn cambios_bruscos_sin_clics_ni_inestabilidad() {
        let fs = 48_000.0;
        let mut p = Peq::new(config(vec![banda(1, Tipo::Campana, 1000.0, 0.0, 1.0)]));
        p.formato(48_000, 1);
        let extremos = [
            banda(1, Tipo::Campana, 20_000.0, 24.0, 30.0),
            banda(1, Tipo::Graves, 20.0, -24.0, 0.1),
            banda(1, Tipo::Agudos, 18_000.0, 24.0, 2.0),
            banda(1, Tipo::Campana, 20.0, -24.0, 30.0),
            banda(1, Tipo::Agudos, 40.0, -24.0, 0.3),
            banda(1, Tipo::Graves, 15_000.0, 24.0, 1.5),
        ];
        let mut fase: f64 = 0.0;
        let mut ultimo = 0.0;
        let mut salto_max: f64 = 0.0;
        for vuelta in 0..120 {
            // Cambios cada 5 ms: más rápidos que la propia transición.
            let mut c = config(vec![extremos[vuelta % extremos.len()].clone()]);
            c.preamp_db = if vuelta % 2 == 0 { -24.0 } else { 0.0 };
            if vuelta % 7 == 6 {
                c.bandas.clear();
            }
            p.configurar(c, true);
            let mut x: Vec<f64> = (0..240)
                .map(|_| {
                    fase += 2.0 * PI * 440.0 / fs;
                    0.05 * fase.sin()
                })
                .collect();
            p.procesar(&mut x);
            for v in x {
                assert!(v.is_finite() && v.abs() < 100.0, "inestable: {v}");
                salto_max = salto_max.max((v - ultimo).abs());
                ultimo = v;
            }
        }
        // Una senoidal de 440 Hz a 0.05 con +48 dB de margen total no puede
        // saltar más que esto entre muestras si no hay discontinuidades.
        assert!(salto_max < 0.2, "salto de {salto_max}");
    }

    fn grafica(puntos: &[(f64, f64)]) -> Grafica {
        Grafica { nombre: "prueba".into(), puntos: puntos.iter().map(|&(f, g)| [f, g]).collect(), activa: true, interpolacion: Default::default() }
    }

    #[test]
    fn grafica_plana_o_apagada_mantiene_el_bypass() {
        let mut c = config(vec![]);
        c.grafica = Some(grafica(&[(20.0, 0.0), (1000.0, 0.0), (20_000.0, 0.0)]));
        assert!(c.plana() && Peq::new(c.clone()).plano());
        c.grafica = Some(Grafica { activa: false, ..grafica(&[(20.0, 6.0), (20_000.0, -3.0)]) });
        assert!(c.plana() && Peq::new(c).plano());
    }

    /// Bandas + curva gráfica: la respuesta medida del procesador coincide
    /// con la que se dibuja.
    #[test]
    fn bandas_y_grafica_suenan_como_se_dibujan() {
        let fs = 48_000u32;
        let mut c = config(vec![banda(1, Tipo::Campana, 3000.0, 6.0, 2.0)]);
        c.grafica = Some(grafica(&[(30.0, 8.0), (100.0, 2.0), (1000.0, -3.0), (8000.0, 4.0), (16_000.0, -2.0)]));
        let mut p = Peq::new(c.clone());
        p.formato(fs, 1);
        let n = fs as usize;
        let mut h = vec![0.0; n];
        h[0] = 1.0;
        p.procesar(&mut h);
        for f in [25.0, 60.0, 250.0, 1000.0, 3000.0, 6000.0, 12_000.0, 19_000.0] {
            let w = 2.0 * PI * f / fs as f64;
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in h.iter().enumerate() {
                re += v * (w * i as f64).cos();
                im -= v * (w * i as f64).sin();
            }
            let medido = db(re * re + im * im);
            let esperado = c.respuesta_db(fs as f64, &[f])[0];
            assert!((medido - esperado).abs() < 1e-3, "{f} Hz: {medido} vs {esperado}");
        }
    }

    /// Poner y quitar la curva en marcha: fundido sin saltos y, al quitarla,
    /// la salida vuelve a ser exactamente la entrada (bypass).
    #[test]
    fn poner_y_quitar_la_grafica_en_marcha() {
        let fs = 44_100.0;
        let mut p = Peq::new(config(vec![]));
        p.formato(44_100, 2);
        let senal = |n0: usize, n: usize| -> Vec<f64> {
            (n0..n0 + n).flat_map(|i| {
                let t = i as f64 / fs;
                let v = 0.2 * (2.0 * PI * 60.0 * t).sin() + 0.1 * (2.0 * PI * 5000.0 * t).sin();
                [v, -v]
            }).collect()
        };
        // Suena sin curva (con DSP: el motor llama a procesar).
        let mut x = senal(0, 22_050);
        let mut c = config(vec![]);
        c.preamp_db = -0.0001;
        p.configurar(c.clone(), false);
        p.procesar(&mut x);
        let mut ultimo = x[x.len() - 2];
        let mut salto_max: f64 = 0.0;
        let mut pos = 22_050;
        let tramo = |p: &mut Peq, salto_max: &mut f64, ultimo: &mut f64, pos: &mut usize| {
            let mut x = senal(*pos, 441);
            p.procesar(&mut x);
            for v in x.iter().step_by(2) {
                assert!(v.is_finite());
                *salto_max = salto_max.max((v - *ultimo).abs());
                *ultimo = *v;
            }
            *pos += 441;
            x
        };
        let mut con = c.clone();
        con.grafica = Some(grafica(&[(40.0, 6.0), (200.0, 0.0), (4000.0, -4.0)]));
        p.configurar(con, true);
        for _ in 0..40 {
            tramo(&mut p, &mut salto_max, &mut ultimo, &mut pos);
        }
        p.configurar(c, true);
        let mut x = Vec::new();
        for _ in 0..40 {
            x = tramo(&mut p, &mut salto_max, &mut ultimo, &mut pos);
        }
        // Senoidal de 0.3 de pico a 5 kHz: entre muestras salta hasta ~0.2.
        assert!(salto_max < 0.3, "salto de {salto_max}");
        assert!(p.saliente.is_none() && p.grafica.is_none());
        let esperado: Vec<f64> = senal(pos - 441, 441).iter().map(|v| v * 10f64.powf(-0.0001 / 20.0)).collect();
        for (a, b) in x.iter().zip(&esperado) {
            assert!((a - b).abs() < 1e-15);
        }
    }

    #[test]
    fn nivel_para_el_aviso_de_volumen() {
        let mut c = config(vec![banda(1, Tipo::Graves, 60.0, 10.0, 0.7)]);
        c.preamp_db = -15.0;
        // Shelf de graves por debajo de 100 Hz: casi solo cuenta el preamp.
        let n = c.nivel_db(44_100.0);
        assert!(n < -13.5 && n > -15.0, "{n}");
        let mut apagada = c.clone();
        apagada.activado = false;
        assert_eq!(apagada.nivel_db(44_100.0), 0.0);
        // Una campana de +6 dB en medio de la banda sube el nivel medio.
        let medio = config(vec![banda(1, Tipo::Campana, 1000.0, 6.0, 0.5)]);
        assert!(medio.nivel_db(44_100.0) > 1.5);
    }

    /// Hallazgo 5: con `sin_denormales` un denormal se lee como cero y un
    /// resultado denormal se escribe como cero.
    #[test]
    fn sin_denormales_los_descarta() {
        std::thread::spawn(|| {
            let diminuto = std::hint::black_box(f64::MIN_POSITIVE);
            assert!((diminuto / 4.0) != 0.0, "sin FTZ el resultado es denormal");
            sin_denormales();
            assert_eq!(std::hint::black_box(diminuto) / 4.0, 0.0);
            let denormal = std::hint::black_box(f64::from_bits(1));
            assert_eq!(denormal * 1.0, 0.0);
        })
        .join()
        .unwrap();
    }

    /// Tras un tono y un silencio largo los estados de los filtros llegan a
    /// cero exacto en lugar de quedarse en valores denormales.
    #[test]
    fn el_silencio_no_deja_denormales() {
        std::thread::spawn(|| {
            sin_denormales();
            let mut p = Peq::new(config(vec![banda(1, Tipo::Graves, 30.0, 8.0, 0.7), banda(2, Tipo::Campana, 3000.0, -4.0, 4.0)]));
            p.formato(44_100, 2);
            let mut x: Vec<f64> = (0..88_200).map(|i| (i as f64 * 0.05).sin() * 0.5).collect();
            p.procesar(&mut x);
            let mut silencio = vec![0.0; 88_200];
            for _ in 0..200 {
                silencio.fill(0.0);
                p.procesar(&mut silencio);
            }
            for b in &p.bandas {
                for e in &b.estados {
                    for v in e {
                        assert!(*v == 0.0 || v.abs() >= f64::MIN_POSITIVE, "denormal: {v:e}");
                    }
                }
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn preamp_automatico_compensa_el_realce() {
        let mut c = config(vec![banda(1, Tipo::Campana, 1000.0, 6.0, 1.0), banda(2, Tipo::Graves, 100.0, 4.0, 0.7)]);
        c.preamp_auto = true;
        let pre = c.preamp_efectivo(44_100.0);
        assert!(pre < -6.0 && pre > -8.5, "{pre}");
        assert!(!c.plana());
        // Solo cortes: no hace falta preamp.
        let mut cortes = config(vec![banda(1, Tipo::Campana, 1000.0, -6.0, 1.0)]);
        cortes.preamp_auto = true;
        assert_eq!(cortes.preamp_efectivo(44_100.0), 0.0);
    }

    /// Comparación A/B: el lado sin EQ es la fuente con su ganancia exacta,
    /// volver al lado con EQ da exactamente lo que daría el PEQ sin
    /// comparación (los filtros nunca se paran) y los cambios no tienen
    /// clics.
    #[test]
    fn comparacion_ab_igualada_y_sin_clics() {
        let fs = 48_000.0;
        let mut c = config(vec![banda(1, Tipo::Graves, 100.0, 8.0, 0.7), banda(2, Tipo::Campana, 3000.0, -4.0, 2.0)]);
        c.preamp_db = -6.0;
        let mut p = Peq::new(c.clone());
        let mut r = Peq::new(c.clone());
        p.formato(48_000, 1);
        r.formato(48_000, 1);
        let mut fase = (0.0f64, 0.0f64);
        let mut fuente = |n: usize| -> Vec<f64> {
            (0..n)
                .map(|_| {
                    fase.0 += 2.0 * PI * 100.0 / fs;
                    fase.1 += 2.0 * PI * 3000.0 / fs;
                    0.3 * fase.0.sin() + 0.3 * fase.1.sin()
                })
                .collect()
        };
        let mut ultimo = 0.0;
        let mut salto_max: f64 = 0.0;
        // Bloques de 10 ms.
        let mut bloque = |p: &mut Peq, r: &mut Peq, x: &[f64]| -> (Vec<f64>, Vec<f64>) {
            let (mut a, mut b) = (x.to_vec(), x.to_vec());
            p.procesar(&mut a);
            r.procesar(&mut b);
            for &v in &a {
                salto_max = salto_max.max((v - ultimo).abs());
                ultimo = v;
            }
            (a, b)
        };
        for _ in 0..20 {
            let x = fuente(480);
            let (a, b) = bloque(&mut p, &mut r, &x);
            assert_eq!(a, b);
        }
        let seco = Igualacion { lado: Lado::B, b_db: -4.0, a_db: 0.0 };
        p.comparar(Some(seco), true);
        assert_eq!(p.lado(), Some(Lado::B));
        assert!(!p.plano());
        for i in 0..20 {
            let x = fuente(480);
            let (a, _) = bloque(&mut p, &mut r, &x);
            if i >= 4 {
                // Pasado el fundido de 40 ms: la fuente a −4 dB, exacta.
                let g = 10f64.powf(-4.0 / 20.0);
                for (y, x) in a.iter().zip(&x) {
                    assert!((y - x * g).abs() < 1e-12);
                }
            }
        }
        // Una medida nueva cambia la ganancia en rampa, sin saltos.
        p.comparar(Some(Igualacion { b_db: -5.5, ..seco }), true);
        for _ in 0..10 {
            let x = fuente(480);
            bloque(&mut p, &mut r, &x);
        }
        p.comparar(Some(Igualacion { lado: Lado::A, ..seco }), true);
        for i in 0..20 {
            let x = fuente(480);
            let (a, b) = bloque(&mut p, &mut r, &x);
            if i >= 4 {
                assert_eq!(a, b, "con EQ suena igual que sin comparación");
            }
        }
        p.comparar(None, true);
        assert_eq!(p.lado(), None);
        for _ in 0..10 {
            let x = fuente(480);
            let (a, b) = bloque(&mut p, &mut r, &x);
            assert_eq!(a, b);
        }
        assert!(!p.comparacion.en_uso());
        // La senoidal de 3 kHz a 0.3 sube como mucho 0.118 por muestra y los
        // graves con +8 dB algo menos: un clic se saldría de esto.
        assert!(salto_max < 0.16, "salto de {salto_max}");
    }

    /// Comparación entre dos perfiles: B arranca con el estado de haber
    /// estado sonando, cada lado suena exactamente como su perfil (con su
    /// ganancia de igualación), intercambiarlos no cambia lo que suena y
    /// quitar el perfil B mientras suena lo lleva a la fuente sin saltos.
    #[test]
    fn comparacion_entre_dos_perfiles() {
        let fs = 48_000.0;
        let mut ca = config(vec![banda(1, Tipo::Graves, 100.0, 6.0, 0.7), banda(2, Tipo::Campana, 3000.0, -4.0, 2.0)]);
        ca.preamp_db = -6.0;
        let mut cb = config(vec![banda(7, Tipo::Agudos, 4000.0, 5.0, 0.7)]);
        cb.grafica = Some(grafica(&[(20.0, 0.0), (200.0, -3.0), (2000.0, 2.0), (20_000.0, 0.0)]));
        cb.preamp_db = -5.0;
        let nuevo = |c: &Config| {
            let mut p = Peq::new(c.clone());
            p.formato(48_000, 1);
            p
        };
        let (mut p, mut ra, mut rb) = (nuevo(&ca), nuevo(&ca), nuevo(&cb));
        let mut fase = (0.0f64, 0.0f64);
        let mut fuente = |n: usize| -> Vec<f64> {
            (0..n)
                .map(|_| {
                    fase.0 += 2.0 * PI * 100.0 / fs;
                    fase.1 += 2.0 * PI * 5000.0 / fs;
                    0.3 * fase.0.sin() + 0.2 * fase.1.sin()
                })
                .collect()
        };
        let mut ultimo = 0.0;
        let mut salto_max: f64 = 0.0;
        // Bloques de 10 ms: (PEQ con comparación, perfil A, perfil B, fuente).
        let mut bloque = |p: &mut Peq, ra: &mut Peq, rb: &mut Peq| {
            let x = fuente(480);
            let (mut y, mut a, mut b) = (x.clone(), x.clone(), x.clone());
            p.procesar(&mut y);
            ra.procesar(&mut a);
            rb.procesar(&mut b);
            for &v in &y {
                salto_max = salto_max.max((v - ultimo).abs());
                ultimo = v;
            }
            (y, a, b, x)
        };
        let igual = |y: &[f64], r: &[f64], g_db: f64, que: &str| {
            let g = 10f64.powf(g_db / 20.0);
            let e = y.iter().zip(r).map(|(y, r)| (y - r * g).abs()).fold(0.0, f64::max);
            assert!(e < 1e-6, "{que}: error {e}");
        };
        for _ in 0..30 {
            bloque(&mut p, &mut ra, &mut rb);
        }
        // B entra sin oírse: ya con el estado de estar sonando.
        p.fijar_b(Some(cb.clone()), None, true);
        assert_eq!(p.config_b(), Some(&cb));
        let ig = Igualacion { lado: Lado::B, a_db: -1.5, b_db: 0.0 };
        p.comparar(Some(Igualacion { lado: Lado::A, ..ig }), true);
        for i in 0..10 {
            // La ganancia de A va en rampa de 50 ms (se está oyendo).
            let (y, a, ..) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 5 {
                igual(&y, &a, -1.5, "A");
            }
        }
        p.comparar(Some(ig), true);
        for i in 0..10 {
            let (y, _, b, _) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 4 {
                igual(&y, &b, 0.0, "B");
            }
        }
        // Intercambiar: B pasa a ser el PEQ y sigue sonando igual.
        assert!(p.intercambiar());
        assert_eq!(p.config(), &cb);
        assert_eq!(p.config_b(), Some(&ca));
        assert_eq!(p.lado(), Some(Lado::A));
        for _ in 0..3 {
            let (y, _, b, _) = bloque(&mut p, &mut ra, &mut rb);
            igual(&y, &b, 0.0, "tras intercambiar");
        }
        p.comparar(Some(Igualacion { lado: Lado::B, a_db: 0.0, b_db: -1.5 }), true);
        for i in 0..10 {
            let (y, a, ..) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 4 {
                igual(&y, &a, -1.5, "B tras intercambiar");
            }
        }
        // Sin perfil B mientras suena: la fuente, en rampa.
        p.fijar_b(None, None, true);
        p.comparar(Some(Igualacion { lado: Lado::B, a_db: 0.0, b_db: 0.0 }), true);
        for i in 0..20 {
            let (y, _, _, x) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 10 {
                igual(&y, &x, 0.0, "fuente");
            }
        }
        // Y otra vez un perfil mientras suena B: entra en rampa, sin clics.
        p.fijar_b(Some(ca.clone()), None, true);
        p.comparar(Some(Igualacion { lado: Lado::B, a_db: 0.0, b_db: -1.5 }), true);
        for i in 0..40 {
            let (y, a, ..) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 30 {
                igual(&y, &a, -1.5, "perfil puesto mientras suena");
            }
        }
        p.comparar(None, true);
        for i in 0..10 {
            let (y, _, b, _) = bloque(&mut p, &mut ra, &mut rb);
            if i >= 5 {
                igual(&y, &b, 0.0, "sin comparación");
            }
        }
        assert!(!p.comparacion.en_uso());
        assert!(p.comparacion.otro.is_none());
        assert!(!p.intercambiar());
        assert!(salto_max < 0.2, "salto de {salto_max}");
    }

    /// Estimación de cuánto sube la sonoridad una EQ: un realce plano de
    /// +5 dB son +5; un realce en subgraves cuenta poco (ponderación K).
    #[test]
    fn sonoridad_estimada() {
        let fs = 48_000.0;
        let mut c = config(vec![]);
        c.grafica = Some(grafica(&[(20.0, 5.0), (20_000.0, 5.0)]));
        let d = c.sonoridad_estimada_db(fs);
        assert!((d - 5.0).abs() < 0.1, "{d}");
        let graves = config(vec![banda(1, Tipo::Graves, 40.0, 10.0, 0.7)]);
        let d = graves.sonoridad_estimada_db(fs);
        assert!(d > 0.0 && d < 1.5, "{d}");
        assert_eq!(config(vec![]).sonoridad_estimada_db(fs), 0.0);
    }
}

